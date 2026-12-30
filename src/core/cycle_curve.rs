//! Файл: core/cycle_curve.rs
//! Что делает: кривая «прибыль от объёма» цикла DEX ↔ DEX (решение 124; техдолг «динамический размер цикла») для общего
//! поиска объёма ядра (size_search.rs, решение 66): объём = вход цикла в базовой монете, расчёт точки — шлюз
//! Venue::dex_cycle_quote (адаптер считает цикл по состоянию пулов в памяти, без узла). Вложение = вход × курс базовой
//! в USDT (Point.invested ≤ бюджета держит size_memo.rs), прибыль = (чистая прибыль цикла в базовой − комиссия займа) ×
//! курс — та же функция, что у порога плана (cycle_plan_flash.rs profit, решение 599; режим кошелька — комиссия 0; все
//! затраты решения 85 — у адаптера). Приход на B не нужен (перевода нет) — arrive = вход.
//! Отказ адаптера: NoRoute (шаг не исполним целиком — объём велик) → TooLarge (меньший объём может подойти);
//! прочее → Stop (расчёт невозможен).
//! Решение 336: batch — пачка входов одновременно (size.parallel_points).
//! Решение 344 (ревью t159 Н7): breaks — изломы ПЕРВОГО пула цикла (вход пула = вход цикла: перевод точный; контракт
//! quote_breaks, продажа базовой). Изломы следующих пулов по входу цикла — через обратный пересчёт выходов предыдущих
//! шагов (точным выходом), не сделано (docs/TASKS.md).
//! Кто вызывает: core/cycle_plan.rs.
//! От чего зависит: core/size.rs (Curve, Point, Fail), core/cycle_plan_flash.rs (profit), gateway (Venue), core/types (DexCycle, CycleQuote).
//! Настройки: нет.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::future::join_all;
use rust_decimal::Decimal;

use crate::core::types::{
    Asset, CycleQuote, DexCycle, DexRoute, RouteHop, RouteLeg, RouteMode, Side,
};
use crate::gateway::contract::Venue;
use crate::gateway::errors::ErrorCode;

use super::size::{Curve, Fail, Point};

/// Кривая одного цикла.
pub struct CycleCurve {
    pub venue: Arc<dyn Venue>,
    pub cycle: DexCycle,
    /// Аудит Base/Ethereum: сеть базовой монеты в каноническом виде — из cycle_plan::direction (None — сеть по умолчанию).
    pub chain: Option<crate::core::types::ChainId>,
    /// Решение 603: вход, который цикл из белого списка уже исполнил (сигнал): исполнимые входы — один отрезок ⇒ отказ
    /// NoRoute ниже него — «слишком мал» (ход округлился в 0). None — как раньше, любой NoRoute — «слишком большой».
    pub done: Option<Decimal>,
}

#[async_trait]
impl Curve for CycleCurve {
    type Data = CycleQuote;

    /// Расчёт на вход qty базовой. Ошибки: TooLarge (шаг не исполним целиком), Stop (прочее).
    async fn at(&mut self, qty: Decimal) -> Result<Point<CycleQuote>, Fail> {
        self.eval(qty).await
    }

    /// Решение 336: пачка входов одновременно (точки независимы; при параллельных точках адаптер считает цикл в потоке
    /// счёта — gateway/calc_share.rs par). Ошибки: у каждой — как at.
    async fn batch(&mut self, qtys: Vec<Decimal>) -> Vec<Result<Point<CycleQuote>, Fail>> {
        let me = &*self;
        join_all(qtys.into_iter().map(|q| me.eval(q))).await
    }

    /// Решение 344 (ревью t159 Н7): изломы первого пула цикла по входу (см. шапку) — объёмы «покупки» (вход цикла).
    /// Ошибок нет: сбой — пусто.
    async fn breaks(
        &mut self,
        _data: &CycleQuote,
        max_qty: Decimal,
        limit: u32,
    ) -> (Vec<Decimal>, Vec<Decimal>) {
        let Some(h) = self.cycle.hops.first() else {
            return (Vec::new(), Vec::new());
        };
        let route = DexRoute {
            mode: RouteMode::Direct,
            legs: vec![RouteLeg {
                share: Decimal::ONE,
                hops: vec![RouteHop {
                    fee_mode: None,
                    family: h.family.clone(),
                    kind: h.kind,
                    pool: h.pool.clone(),
                }],
                expected_out: Decimal::ZERO,
            }],
            block: self.cycle.block,
            gas_units: 0,
            executable: true,
            exec_note: None,
        };
        let base = Asset {
            chain: self.chain.clone(),
            ticker: self.cycle.base_ticker.clone(),
            contract: Some(self.cycle.base),
        };
        let ask = super::ask::Ask::dex_dex(self.venue.as_ref(), base);
        let r = ask.breaks_of(Side::Sell, &route, max_qty, limit);
        (r.await.unwrap_or_default(), Vec::new())
    }
}

impl CycleCurve {
    /// Расчёт одного входа (общий для at и batch). Ошибки: как at.
    async fn eval(&self, qty: Decimal) -> Result<Point<CycleQuote>, Fail> {
        match self.venue.dex_cycle_quote(&self.cycle, qty, false).await {
            Ok(c) => Ok(point(qty, c)),
            Err(e) if e.code == ErrorCode::NoRoute => Err(refuse(self.done, qty, e.message)),
            Err(e) => Err(Fail::Stop(e.message)),
        }
    }
}

/// Что делает: вид отказа NoRoute (см. CycleCurve.done). Принимает: исполненный вход, вход расчёта, причину. Ошибок нет.
pub fn refuse(done: Option<Decimal>, qty: Decimal, why: String) -> Fail {
    if done.is_some_and(|d| qty < d) {
        Fail::TooSmall(why)
    } else {
        Fail::TooLarge(why)
    }
}

/// Что делает: точка кривой из расчёта цикла (см. шапку). Принимает: вход, расчёт адаптера. Возвращает: точку. Ошибок
/// нет.
pub fn point(qty: Decimal, c: CycleQuote) -> Point<CycleQuote> {
    Point {
        qty,
        invested: qty * c.base_usdt,
        arrive: qty,
        profit: super::cycle_plan_flash::profit(&c),
        data: c,
    }
}
