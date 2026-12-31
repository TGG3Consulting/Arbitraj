//! Reprice a smaller prepared DEX buy on the ordinary CEX exit model. Only the
//! paying variants consume this result. Dispatch never waits for the worker.
use std::{future::Future, sync::Arc, time::Instant};

use rust_decimal::Decimal;
use tokio::sync::oneshot;

use super::{costs::Calc, costs_types::CostLine, engine::Core, frozen::Frozen, types::Side};
use crate::{gateway::tip_budget::ProfitBudget, settings::read::At};

pub(super) type SellBand = Arc<crate::gateway::price_band::PriceBand>;
type Evidence = (Core, Arc<Calc>, Option<Frozen>, Option<SellBand>);
type ResultAt = Option<(Decimal, Instant)>;
tokio::task_local! { static EVIDENCE: Option<Evidence>; }

pub(super) async fn scope<T>(evidence: Option<Evidence>, future: impl Future<Output = T>) -> T {
    EVIDENCE.scope(evidence, future).await
}

/// Called once per final preparation only when expected wallet output shrinks.
/// No probes, live quotes, balance reads or order placement in this task.
pub(crate) fn reduced_buy(expected: Decimal, paid: Decimal) -> Option<oneshot::Receiver<ResultAt>> {
    let (core, plan, frozen, band) = EVIDENCE.try_with(Clone::clone).ok()??;
    if paid <= Decimal::ZERO || expected <= Decimal::ZERO || expected >= plan.qty {
        return None;
    }
    let (send, receive) = oneshot::channel();
    // Решение 502: класс срочности родителя (Trade на пути сделки) — в задачу (task_local не наследуется).
    tokio::spawn(crate::gateway::urgency::inherit(async move {
        if !send.is_closed() {
            let result = Box::pin(reprice(&core, &plan, frozen, band, expected, paid)).await;
            let _ = send.send(result);
        }
    }));
    Some(receive)
}

/// Прибыль плана, если покупка принесёт `expected` за `paid`, и срок, до которого она верна. None — не посчитать. Открыта для теста решения 770. Ошибок нет.
pub async fn reprice(
    core: &Core,
    plan: &Calc,
    frozen: Option<Frozen>,
    band: Option<SellBand>,
    expected: Decimal,
    paid: Decimal,
) -> ResultAt {
    use crate::gateway::contract::VenueKind;
    let d = &plan.direction;
    if super::trade_ops::kind(core, &d.sell_on).ok()? != VenueKind::Cex
        || super::ride_settled::unsure(core, d).is_some()
    {
        return None;
    }
    let sales_before = super::ride_settled::before(core, d).ok()?;
    // A missing optional archive needs only the sell-side CEX book.
    let (snapshot, decided) = match frozen {
        Some(f) => (f.b, f.decided?),
        None => {
            let settings = core.inner.deps.settings.pinned();
            let b = super::frozen::side(core, d, &d.sell_on, Side::Sell, None)
                .await
                .ok()?;
            (b, super::frozen::decision(core, plan, settings).ok()?)
        }
    };
    let cx = &decided.cx;
    let pair = cx.pair_b.as_ref()?;
    if cx.a.info.is_some()
        || cx.b.info.is_none()
        || super::net_cash::of_dir(core, d).map_or(true, |n| cx.quote.iter().any(|q| *q != n))
    {
        return None;
    }
    // Решение 770: цены пары — коридор биржи и её уровни сверяются в них; в валюту сети котировку переводит costs_exit.rs.
    let snapshot = snapshot.raw();
    let book = snapshot.own()?;
    let ttl = decided
        .settings
        .integer(
            "venue.book_stale_ms",
            At {
                venue: Some(&d.sell_on.0),
                coin: None,
            },
        )
        .ok()?;
    let expiry = ProfitBudget::deadline(book.at(), ttl)?;
    let (offset, group) = super::tip_reprice_source::competition(core, d)?;
    let ahead = if offset > Decimal::ZERO {
        let q = snapshot.price_own(offset).await.ok()?;
        if q.fillable_qty < offset {
            return None;
        }
        Some(q)
    } else {
        None
    };
    let shared_return =
        group.is_some() && super::tip_reprice_source::shared_return(core, cx, plan, &decided.plan);
    let source = super::tip_reprice_source::Exit {
        core,
        book: &snapshot,
        plan: &decided.plan,
        ahead,
        shared_return,
    };
    // expected is the net wallet output of the prepared swap. Buy tax already
    // included in the swap price must not be withdrawn from that amount again.
    let buy_avg = paid.checked_div(expected)?;
    let sale = Box::pin(super::costs_exit::calculate(
        cx,
        &source,
        expected,
        buy_avg,
        vec![],
        None,
    ))
    .await
    .ok()?;
    // Respect the IOC price band read by this order's precheck. Its observed
    // bounds may be reused only on the very book used to admit that order.
    if pair.price_band.is_some() || band.is_some() {
        let worst = |qty| book.deepest(Side::Sell, qty).map(|p| p.get());
        let target_price = worst(sale.sell_qty.checked_add(offset)?)?;
        let old_price = || offset.is_zero().then(|| worst(plan.sell_qty)).flatten();
        if !band_allows(
            book.at() == plan.sell_quote.at,
            band.as_deref(),
            target_price,
            old_price,
        ) {
            return None;
        }
    }
    super::ride_trail::check(
        core,
        &super::coin_key::CoinKey::of(&d.asset),
        &d.sell_on,
        &sale.qb,
    )
    .ok()?;
    super::ride_settled::after(core, d, sales_before).ok()?;
    if super::tip_reprice_source::competition(core, d) != Some((offset, group)) {
        return None;
    }
    let profit = net_after_purchase(sale.proceeds, sale.costs_usdt, paid, &plan.costs)?;
    Some((profit, expiry))
}

fn band_allows(
    same_book: bool,
    band: Option<&crate::gateway::price_band::PriceBand>,
    price: Decimal,
    old_price: impl FnOnce() -> Option<Decimal>,
) -> bool {
    same_book
        && match band {
            Some(band) => band.miss(Side::Sell, price).is_none(),
            None => old_price() == Some(price),
        }
}

fn net_after_purchase(
    proceeds: Decimal,
    exit_costs: Decimal,
    paid: Decimal,
    lines: &[CostLine],
) -> Option<Decimal> {
    let buy_fees = lines
        .iter()
        .filter(|line| line.stage == "A" && !line.in_price && !line.in_qty)
        .try_fold(Decimal::ZERO, |sum, line| sum.checked_add(line.usdt?))?;
    proceeds
        .checked_sub(paid)?
        .checked_sub(buy_fees.checked_add(exit_costs)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn beldex_replay_sells_only_full_bingx_lots_on_the_recorded_depth() {
        use crate::core::types::PriceLevel;
        use crate::gateway::{events::SpotPairState, frozen::walk};
        let p: Value = serde_json::from_str(include_str!(
            "../../tests/data/bsc_ur_tip/beldex-admission.json"
        ))
        .unwrap();
        let sym = &p["symbol"];
        let rule = |key: &str| sym[key].to_string().parse::<Decimal>().unwrap();
        let pair = SpotPairState {
            ticker: "BELDEX".into(),
            status: sym["status"].as_i64().unwrap(),
            online: true,
            api_buy: sym["apiStateBuy"].as_bool().unwrap(),
            api_sell: sym["apiStateSell"].as_bool().unwrap(),
            step_size: rule("stepSize"),
            min_qty: Some(rule("minQty")),
            max_qty: Some(rule("maxQty")),
            min_notional: Some(rule("minNotional")),
            max_notional: Some(rule("maxNotional")),
            order_block: None,
            price_band: None,
            cash: crate::core::types::Cash::Base,
        };
        let bids: Vec<PriceLevel> = p["bids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| PriceLevel {
                price: b[0].as_str().unwrap().parse().unwrap(),
                qty: b[1].as_str().unwrap().parse().unwrap(),
            })
            .collect();
        let qty: Decimal = "873.066893614".parse().unwrap();
        let lots = super::super::costs_quote::floor_step(qty, Some(&pair));
        assert_eq!(lots, Decimal::from(873));
        let (filled, gross) = walk(&bids, lots);
        assert_eq!(filled, lots);
        assert_eq!(gross, "60.500216".parse().unwrap());
        assert!(
            super::super::costs_quote::order_limits("bingx", Some(&pair), lots, bids[2].price)
                .is_ok()
        );
        assert!(
            super::super::costs_quote::order_limits(
                "bingx",
                Some(&pair),
                Decimal::ONE,
                bids[0].price
            )
            .is_err()
        );
        let (_, original) = walk(&bids, p["qty"].as_str().unwrap().parse().unwrap());
        assert_eq!(original, "60.513978".parse().unwrap());
        // Identical swap input, the reported entry costs including the original
        // reserve, and the executable revenue from the smaller CEX order.
        let paid: Decimal = "57.176770679384455891".parse().unwrap();
        let costs: Decimal = p["costs_usdt"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            (gross - paid - costs).round_dp(8),
            "0.86457292".parse().unwrap()
        );
    }

    #[test]
    fn sell_band_from_the_same_precheck_accepts_a_new_level_only_inside_the_observed_bounds() {
        use crate::gateway::price_band::PriceBand;
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        let old = || Some(d("0.06866"));
        let next = d("0.06896");
        let mut band = PriceBand {
            sell_min: old(),
            sell_max: Some(next),
            ..Default::default()
        };
        assert!(band_allows(true, Some(&band), next, old));
        assert!(!band_allows(false, Some(&band), next, old));
        assert!(!band_allows(true, None, next, old));
        assert!(band_allows(true, None, old().unwrap(), old));
        band.sell_max = old();
        assert!(!band_allows(true, Some(&band), next, old));
    }

    #[test]
    fn recorded_beldex_costs_recover_the_admitted_profit_without_double_charging_the_swap() {
        let plan: Value = serde_json::from_str(include_str!(
            "../../tests/data/bsc_ur_tip/beldex-admission.json"
        ))
        .unwrap();
        let dec = |v: &Value| v.as_str().unwrap().parse::<Decimal>().unwrap();
        let mut buy = Vec::new();
        let mut exit_costs = Decimal::ZERO;
        for row in plan["costs"].as_array().unwrap() {
            let usdt = dec(&row["usdt"]);
            let in_price = row["in_price"].as_bool().unwrap();
            let in_qty = row["in_qty"].as_bool().unwrap();
            if row["stage"] == "A" {
                buy.push(CostLine {
                    kind: serde_json::from_value(row["kind"].clone()).unwrap(),
                    stage: "A",
                    amount: dec(&row["amount"]),
                    asset: row["asset"].as_str().unwrap().into(),
                    usdt: Some(usdt),
                    in_price,
                    in_qty,
                    step: None,
                });
            } else if !in_price && !in_qty {
                exit_costs += usdt;
            }
        }
        let proceeds = dec(&plan["proceeds"]);
        let paid = dec(&plan["invested"]);
        let net = dec(&plan["profit_usd"]);
        assert_eq!(
            net_after_purchase(proceeds, exit_costs, paid, &buy),
            Some(net)
        );
        buy.iter_mut()
            .find(|c| !c.in_price && !c.in_qty)
            .unwrap()
            .usdt = None;
        assert_eq!(net_after_purchase(proceeds, exit_costs, paid, &buy), None);
    }
}
