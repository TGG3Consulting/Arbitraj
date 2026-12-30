//! Файл: core/cash_route_final.rs
//! Что делает: решение 770, П4.2 — окончательный расчёт плана у направления с маршрутами возврата (DirCtx.cash): тот же полный расчёт costs.rs по живым данным, а
//! маршрут, чья цена вошла в прибыль, кладётся в план — тем же значением, второго выбора нет. Всё — внутри признака «финальная котировка» (quote_stage.rs).
//! Котировка обмена на кошельке DEX — одна, по локальным пулам, вместе с котировкой покупки: расчёт её не ждёт отдельно. Минимумы обмена, вывода и депозита
//! сверяются и с выручкой по худшей цене продажи — той же, что пойдёт в ордер.
//! Кто вызывает: final_depth.rs (evaluate) — только при маршрутах. От чего зависит: costs.rs, costs_source.rs (Live), cash_route.rs, cash_route_cost.rs.
//! Настройки: нет.

use std::sync::OnceLock;

use rust_decimal::Decimal;

use crate::core::types::{Cost, Direction, OwnPx, Quote};

use super::cash_route::Routes;
use super::cash_route_cost::{self as cost, Amount, Wallet};
use super::convert::Rates;
use super::costs::{Calc, Live, Source};
use super::dirctx::DirCtx;
use super::engine::Core;
use super::final_depth::Observation;
use super::size::Fail;

/// Живой источник, который запоминает выбранный маршрут.
struct Final<'a> {
    live: Live<'a>,
    cx: &'a DirCtx,
    routes: &'a Routes,
    /// Котировка кошелька этого расчёта: подбор брал свою, на другом объёме и раньше.
    wallet: Wallet,
    /// Худшая цена продажи и её доля от средней.
    worst: OnceLock<(OwnPx, Decimal)>,
    /// Номер маршрута, чья цена вошла в расчёт.
    route: OnceLock<usize>,
}

/// Что делает: окончательный расчёт на объём с маршрутом в плане. Принимает: ядро, контекст, его маршруты, объём, замер глубины. Ошибки: как у costs.rs evaluate.
pub(super) async fn evaluate(core: &Core, cx: &DirCtx, routes: &Routes, qty: Decimal, capture: Option<&mut Observation>) -> Result<Calc, Fail> {
    let live = Live { core, src: None };
    let src = Final { live, cx, routes, wallet: Wallet::default(), worst: OnceLock::new(), route: OnceLock::new() };
    let work = super::costs::evaluate_observed(cx, qty, &src, None, capture);
    let mut plan = crate::gateway::quote_stage::final_scope(work).await?;
    if let (Some(i), Some((worst, _))) = (src.route.get(), src.worst.get()) {
        super::cash_route::attach(cx, &mut plan, routes.all[*i].clone(), *worst);
    }
    Ok(plan)
}

impl Source for Final<'_> {
    /// Котировка стороны; у покупки рядом считается обмен на кошельке, если он есть в маршруте. Ошибки: как у Live.
    async fn quote(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        if sell || !self.routes.on_wallet() {
            return self.live.quote(d, sell, qty).await;
        }
        let swap = Box::pin(cost::warm(self.live.core, self.cx, self.routes, &self.wallet, qty));
        tokio::join!(self.live.quote(d, sell, qty), swap).0
    }

    async fn fillable(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Decimal, Fail> {
        self.live.fillable(d, sell, qty).await
    }

    fn worst(&self, d: &Direction, sell: bool, qty: Decimal, avg: Decimal) -> Result<OwnPx, Fail> {
        let px = self.live.worst(d, sell, qty, avg)?;
        if sell {
            let share = if avg > Decimal::ZERO { (px.get() / avg).min(Decimal::ONE) } else { Decimal::ONE };
            let _ = self.worst.set((px, share));
        }
        Ok(px)
    }

    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.live.withdraw(cx, amount).await
    }

    /// Возврат по самому дешёвому маршруту; какой это маршрут — запоминается. Ошибки: как у cash_route_cost.rs ret.
    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        let worst = self.worst.get().map_or(Decimal::ONE, |(_, share)| *share);
        let shared = self.live.shared(&cx.dir);
        let (i, costs) = Box::pin(cost::priced(self.live.core, cx, self.routes, &self.wallet, Amount { sum: amount, worst }, shared)).await?;
        let _ = self.route.set(i);
        Ok(costs)
    }

    async fn rates(&self, cx: &DirCtx, coin: &str, price: Decimal, must: &[Cost]) -> Result<Rates, Fail> {
        self.live.rates(cx, coin, price, must).await
    }
}
