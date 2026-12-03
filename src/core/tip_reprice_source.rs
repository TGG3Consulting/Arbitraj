//! Inputs for an exit-only reprice of a direct DEX buy. Every quote uses the
//! same in-memory CEX book, including other group sales ahead of this order.
use rust_decimal::Decimal;
use crate::gateway::frozen::{QuoteSnapshot, deepest};
use super::{
    convert::Rates, costs_source::Source, dirctx::DirCtx, engine::Core,
    plan_costs::PlanCosts, size::Fail, types::{Cost, Direction, Quote, Side},
};

pub(super) struct Exit<'a> {
    pub core: &'a Core,
    pub book: &'a QuoteSnapshot,
    pub plan: &'a PlanCosts,
    pub ahead: Option<Quote>,
    pub shared_return: bool,
}

pub(super) fn competition(core: &Core, d: &Direction) -> (Decimal, Option<String>) {
    if super::ride_quote::idle(core, d) { return (Decimal::ZERO, None); }
    (super::ride_quote::sell_ahead(core, d), super::coin_ride::group_running(core, d))
}

/// A group can have been created by this order after its initial precheck.
/// Only continue a shared return when the accepted plan actually used it.
pub(super) fn shared_return(cx: &DirCtx, calc: &super::costs::Calc, plan: &PlanCosts) -> bool {
    let Some(info) = &cx.usdt_b else { return false; };
    if !cx.return_per_trade || info.withdraw_fee.unwrap_or_default() <= Decimal::ZERO { return false; }
    let asset = &info.asset.ticker;
    let sale_fee: Decimal = calc.sell_quote.costs.iter()
        .filter(|c| !c.in_price && c.paid_in.is_none() && &c.asset == asset)
        .map(|c| c.amount).sum();
    let net = calc.proceeds - sale_fee;
    let Ok(shared) = super::costs_withdraw::return_b_top_up(cx, net) else { return false; };
    let original: Decimal = plan.returns.iter().filter(|c| &c.asset == asset).map(|c| c.amount).sum();
    !plan.returns.is_empty() && shared.iter().map(|c| c.amount).sum::<Decimal>() == original
}

impl Exit<'_> {
    fn total(&self, qty: Decimal) -> Result<Decimal, Fail> {
        let offset = self.ahead.as_ref().map_or(Decimal::ZERO, |q| q.qty);
        qty.checked_add(offset).ok_or_else(|| Fail::Stop("group sell quantity overflow".into()))
    }
}

impl Source for Exit<'_> {
    async fn quote(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        if !sell { return Err(Fail::Stop("exit source only quotes a sale".into())); }
        let quote = self.book.quote(self.total(qty)?).await
            .map_err(|e| super::costs_quote::classify(&d.sell_on.0, &e))?;
        let quote = match &self.ahead {
            Some(a) => super::ride_quote::marginal(&quote, a, qty, a.qty),
            None => quote,
        };
        Ok(super::venue_ticker::quote_back(self.core, &d.asset, &d.sell_on, quote))
    }

    fn worst(&self, _: &Direction, sell: bool, qty: Decimal, _: Decimal) -> Result<Decimal, Fail> {
        let book = self.book.book().ok_or_else(|| Fail::Stop("CEX book missing".into()))?;
        if !sell { return Err(Fail::Stop("exit source only quotes a sale".into())); }
        deepest(book, Side::Sell, self.total(qty)?).ok_or_else(|| Fail::TooLarge("CEX sell depth".into()))
    }

    async fn withdraw(&self, cx: &DirCtx, qty: Decimal) -> Result<Vec<Cost>, Fail> {
        Ok(self.plan.withdraw(cx, qty))
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        if self.shared_return { return super::costs_withdraw::return_b_top_up(cx, amount); }
        let info = cx.usdt_b.as_ref().ok_or_else(|| Fail::Stop("missing CEX return network".into()))?;
        Ok(vec![super::costs_withdraw::cex_return_fee(info, amount)?])
    }

    async fn rates(&self, cx: &DirCtx, coin: &str, price: Decimal, costs: &[Cost]) -> Result<Rates, Fail> {
        self.plan.rates(cx, coin, price, costs)
    }
}
