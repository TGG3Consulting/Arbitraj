//! Reprice a smaller prepared DEX buy on the ordinary CEX exit model. Only the
//! paying variants consume this result. Dispatch never waits for the worker.
use std::{future::Future, sync::Arc, time::Instant};

use rust_decimal::Decimal;
use tokio::sync::oneshot;

use super::{costs::Calc, costs_types::CostLine, engine::Core, frozen::Frozen, types::Side};
use crate::{gateway::tip_budget::ProfitBudget, settings::read::At};

type Evidence = (Core, Arc<Calc>, Option<Frozen>);
type ResultAt = Option<(Decimal, Instant)>;
tokio::task_local! { static EVIDENCE: Option<Evidence>; }

pub(super) async fn scope<T>(evidence: Option<Evidence>, future: impl Future<Output = T>) -> T {
    EVIDENCE.scope(evidence, future).await
}

/// Called once per final preparation only when expected wallet output shrinks.
/// No probes, live quotes, balance reads or order placement in this task.
pub(crate) fn reduced_buy(expected: Decimal, paid: Decimal) -> Option<oneshot::Receiver<ResultAt>> {
    let (core, plan, frozen) = EVIDENCE.try_with(Clone::clone).ok()??;
    if paid <= Decimal::ZERO || expected <= Decimal::ZERO || expected >= plan.qty {
        return None;
    }
    let (send, receive) = oneshot::channel();
    tokio::spawn(async move {
        if !send.is_closed() {
            let result = Box::pin(reprice(&core, &plan, frozen, expected, paid)).await;
            let _ = send.send(result);
        }
    });
    Some(receive)
}

async fn reprice(core: &Core, plan: &Calc, frozen: Option<Frozen>, expected: Decimal, paid: Decimal) -> ResultAt {
    use crate::{gateway::contract::VenueKind, settings::evm_profiles::LEDGER_QUOTE};
    let d = &plan.direction;
    if super::trade_ops::kind(core, &d.sell_on).ok()? != VenueKind::Cex
        || (!super::ride_quote::idle(core, d) && super::ride_quote::sell_ahead(core, d) > Decimal::ZERO)
        || super::ride_settled::unsure(core, d).is_some()
    {
        return None;
    }
    let sales_before = super::ride_settled::before(core, d).ok()?;
    // The archived decision already has both quotes, limits and transfer costs.
    // When the optional archive is disabled, take the same memory-only snapshot.
    let frozen = match frozen {
        Some(f) => f,
        None => Box::pin(super::frozen::take(core, plan)).await.ok()?,
    };
    let decided = frozen.decided.as_deref()?;
    let cx = &decided.cx;
    let pair = cx.pair_b.as_ref()?;
    if cx.a.info.is_some() || cx.b.info.is_none() || cx.quote.iter().any(|q| q != LEDGER_QUOTE) {
        return None;
    }
    let book = frozen.book(true)?;
    let ttl = decided.settings.integer("venue.book_stale_ms", At { venue: Some(&d.sell_on.0), coin: None }).ok()?;
    let expiry = ProfitBudget::deadline(book.received_at, ttl)?;
    let source = super::costs_source::Live { core, src: Some(&frozen) };
    // expected is the net wallet output of the prepared swap. Buy tax already
    // included in the swap price must not be withdrawn from that amount again.
    let buy_avg = paid.checked_div(expected)?;
    let sale = Box::pin(super::costs_exit::calculate(cx, &source, expected, buy_avg, vec![], None)).await.ok()?;
    // Dynamic price bands from the pre-order check aren't stored in Calc. An
    // identical IOC limit in the same book inherits the original price check.
    if pair.price_band.is_some() {
        if book.received_at != plan.sell_quote.at { return None; }
        let worst = |qty| crate::gateway::frozen::deepest(book, Side::Sell, qty);
        if worst(plan.sell_qty)? != worst(sale.sell_qty)? { return None; }
    }
    super::ride_trail::check(core, &super::coin_key::CoinKey::of(&d.asset), &d.sell_on, &sale.qb).ok()?;
    super::ride_settled::after(core, d, sales_before).ok()?;
    let profit = net_after_purchase(sale.proceeds, sale.costs_usdt, paid, &plan.costs)?;
    Some((profit, expiry))
}

fn net_after_purchase(proceeds: Decimal, exit_costs: Decimal, paid: Decimal, lines: &[CostLine]) -> Option<Decimal> {
    let buy_fees = lines.iter().filter(|line| line.stage == "A" && !line.in_price && !line.in_qty)
        .try_fold(Decimal::ZERO, |sum, line| sum.checked_add(line.usdt?))?;
    proceeds.checked_sub(paid)?.checked_sub(buy_fees.checked_add(exit_costs)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn recorded_beldex_costs_recover_the_admitted_profit_without_double_charging_the_swap() {
        let plan: Value = serde_json::from_str(include_str!("../../tests/data/bsc_ur_tip/beldex-admission.json")).unwrap();
        let dec = |v: &Value| v.as_str().unwrap().parse::<Decimal>().unwrap();
        let mut buy = Vec::new();
        let mut exit_costs = Decimal::ZERO;
        for row in plan["costs"].as_array().unwrap() {
            let usdt = dec(&row["usdt"]);
            let in_price = row["in_price"].as_bool().unwrap();
            let in_qty = row["in_qty"].as_bool().unwrap();
            if row["stage"] == "A" {
                buy.push(CostLine {
                    kind: serde_json::from_value(row["kind"].clone()).unwrap(), stage: "A",
                    amount: dec(&row["amount"]), asset: row["asset"].as_str().unwrap().into(),
                    usdt: Some(usdt), in_price, in_qty, step: None,
                });
            } else if !in_price && !in_qty {
                exit_costs += usdt;
            }
        }
        let proceeds = dec(&plan["proceeds"]);
        let paid = dec(&plan["invested"]);
        let net = dec(&plan["profit_usd"]);
        assert_eq!(net_after_purchase(proceeds, exit_costs, paid, &buy), Some(net));
        buy.iter_mut().find(|c| !c.in_price && !c.in_qty).unwrap().usdt = None;
        assert_eq!(net_after_purchase(proceeds, exit_costs, paid, &buy), None);
    }
}
