//! Inputs for an exit-only reprice of a direct DEX buy. Every quote uses the
//! same in-memory CEX book, including other group sales ahead of this order.
use super::{
    ask::View,
    cash_route_cost::{Amount, Wallet},
    convert::Rates,
    costs_source::Source,
    dirctx::DirCtx,
    engine::Core,
    plan_costs::PlanCosts,
    size::Fail,
    types::{Cost, Direction, OwnPx, Quote, Side},
};
use rust_decimal::Decimal;

pub(super) struct Exit<'a> {
    pub core: &'a Core,
    pub book: &'a View,
    pub plan: &'a PlanCosts,
    pub ahead: Option<Quote>,
    pub shared_return: bool,
}

/// Monetary units ahead (decision 561, R8: in units of B) and the running group. None — the
/// amount ahead cannot be stated in units of B (ride_ahead.rs); the reprice is then skipped.
pub(super) fn competition(core: &Core, d: &Direction) -> Option<(Decimal, Option<String>)> {
    if super::ride_quote::idle(core, d) {
        return Some((Decimal::ZERO, None));
    }
    Some((
        super::ride_quote::sell_ahead(core, d).ok()?,
        super::coin_ride::group_running(core, d),
    ))
}

/// A group can have been created by this order after its initial precheck.
/// Only continue a shared return when the accepted plan actually used it.
pub(super) fn shared_return(core: &Core, cx: &DirCtx, calc: &super::costs::Calc, plan: &PlanCosts) -> bool {
    // Решение 770: у плана с маршрутом это записано в нём самом.
    if let Some(route) = calc.cash.as_ref().and_then(|c| c.route.as_ref()) {
        return route.shared;
    }
    let Some(info) = &cx.usdt_b else {
        return false;
    };
    if !cx.return_per_trade || info.withdraw_fee.unwrap_or_default() <= Decimal::ZERO {
        return false;
    }
    let asset = &info.asset.ticker;
    let sale_fee: Decimal = calc
        .sell_quote
        .costs
        .iter()
        .filter(|c| !c.in_price && c.paid_in.is_none() && &c.asset == asset)
        .map(|c| c.amount)
        .sum();
    let net = calc.proceeds - sale_fee;
    let Ok(shared) = super::costs_withdraw::top_up_return(&core.inner.deps, cx, net) else {
        return false;
    };
    let original: Decimal = plan
        .returns
        .iter()
        .filter(|c| &c.asset == asset)
        .map(|c| c.amount)
        .sum();
    !plan.returns.is_empty() && shared.iter().map(|c| c.amount).sum::<Decimal>() == original
}

impl Exit<'_> {
    fn total(&self, qty: Decimal) -> Result<Decimal, Fail> {
        let offset = self.ahead.as_ref().map_or(Decimal::ZERO, |q| q.qty);
        qty.checked_add(offset)
            .ok_or_else(|| Fail::Stop("group sell quantity overflow".into()))
    }
}

fn group_quote(total: Quote, ahead: Option<&Quote>, qty: Decimal) -> Quote {
    match ahead {
        Some(a) => super::ride_quote::marginal(&total, a, qty, a.qty),
        None => total,
    }
}

impl Source for Exit<'_> {
    async fn quote(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        if !sell {
            return Err(Fail::Stop("exit source only quotes a sale".into()));
        }
        let quote = self
            .book
            .price_own(self.total(qty)?)
            .await
            .map_err(|e| super::costs_quote::classify(&d.sell_on.0, &e))?;
        let quote = group_quote(quote, self.ahead.as_ref(), qty);
        Ok(super::venue_ticker::quote_back(
            self.core, &d.asset, &d.sell_on, quote,
        ))
    }

    fn worst(&self, _: &Direction, sell: bool, qty: Decimal, _: Decimal) -> Result<OwnPx, Fail> {
        let book = self
            .book
            .own()
            .ok_or_else(|| Fail::Stop("CEX book missing".into()))?;
        if !sell {
            return Err(Fail::Stop("exit source only quotes a sale".into()));
        }
        book.deepest(Side::Sell, self.total(qty)?)
            .ok_or_else(|| Fail::TooLarge("CEX sell depth".into()))
    }

    async fn withdraw(&self, cx: &DirCtx, qty: Decimal) -> Result<Vec<Cost>, Fail> {
        Ok(self.plan.withdraw(cx, qty))
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        // Решение 770: возврат по маршруту плана (frozen.rs), с обменами валют.
        if let Some(routes) = &cx.cash {
            if !self.shared_return {
                return Box::pin(super::cash_route_cost::ret(self.core, cx, routes, amount, false)).await;
            }
            // Докупка: о деньгах группы отдельно не спрашиваем — как в окончательном расчёте.
            let (wallet, amount) = (Wallet::last(), Amount { sum: amount, worst: Decimal::ONE });
            return Box::pin(super::cash_route_cost::priced(self.core, cx, &routes.all, &wallet, amount, true)).await.map(|(_, costs)| costs);
        }
        if self.shared_return {
            return super::costs_withdraw::top_up_return(&self.core.inner.deps, cx, amount);
        }
        let info = cx
            .usdt_b
            .as_ref()
            .ok_or_else(|| Fail::Stop("missing CEX return network".into()))?;
        Ok(vec![super::costs_withdraw::cex_return_fee(info, amount)?])
    }

    async fn rates(
        &self,
        cx: &DirCtx,
        coin: &str,
        price: Decimal,
        costs: &[Cost],
    ) -> Result<Rates, Fail> {
        self.plan.rates(cx, coin, price, costs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::types::{Asset, OrderBook, PriceLevel, VenueId},
        gateway::frozen::{BookFee, FrozenBook},
    };
    use serde_json::Value;

    #[test]
    fn another_group_order_ahead_uses_its_real_levels_and_leaves_only_marginal_fees() {
        let v: Value = serde_json::from_str(include_str!(
            "../../tests/data/bsc_ur_tip/beldex-admission.json"
        ))
        .unwrap();
        let bids = v["bids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|level| PriceLevel {
                price: level[0].as_str().unwrap().parse().unwrap(),
                qty: level[1].as_str().unwrap().parse().unwrap(),
            })
            .collect();
        let received_at =
            chrono::DateTime::from_timestamp_nanos(v["book_received_ns"].as_i64().unwrap());
        let asset = Asset {
            chain: None,
            contract: None,
            ticker: "BELDEX".into(),
        };
        let venue = VenueId("bingx".into());
        let book = FrozenBook {
            book: OrderBook {
                venue: venue.clone(),
                asset: asset.clone(),
                bids,
                asks: vec![],
                exchange_time: None,
                received_at,
                cash: crate::core::types::Cash::Base,
            },
            venue,
            asset,
            side: Side::Sell,
            taken_at: received_at,
            fee: BookFee::in_received(Decimal::new(1, 3), Side::Sell, "BELDEX", "USDT"),
        };
        let qty = Decimal::from(873);
        let off = book.price(Decimal::new(2887, 1));
        let group = group_quote(book.price(qty + off.qty), Some(&off), qty);
        let single = group_quote(book.price(qty), None, qty);
        assert_eq!(
            (group.avg_price * qty).round_dp(6),
            "60.205772".parse().unwrap()
        );
        assert_eq!(
            (single.avg_price * qty).round_dp(6),
            "60.500216".parse().unwrap()
        );
        assert_eq!(group.costs[0].amount, "0.060205772".parse().unwrap());
    }
}
