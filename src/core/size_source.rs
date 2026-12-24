//! Файл: core/size_source.rs (модуль size_curve::size_source)
//! Что делает: решение 642 — чем подбор объёма берёт котировки сторон. Выбор — параметр типа, проверок при работе нет:
//! - Plain — прежняя кривая CoreCurve с источником costs::Live: предпроверка, refit, теневой расчёт, экран;
//! - WithMemory — расчёт кандидата (core/size_topup.rs): точка подбора спрашивает площадку методом контракта quote_for_size
//!   (у DEX — память подбора, у биржи — тот же quote). Всё прочее — через Live: доля глубины h, худшая цена, вывод,
//!   возврат, курсы. Финальная котировка кандидата — не кривая (profit.rs final_calc), её это не касается.
//!
//! Идёт докупка монеты (ride_quote.rs) или исход нашей продажи неизвестен (ride_settled.rs) — котировка через Live, как
//! раньше; началась докупка — до конца этого подбора: короб подбора наполнен без опоры памяти.
//! Кто вызывает: core/profit.rs (decide_from), core/size_topup.rs (WithMemory); decide_capped — все прежние вызовы.
//! От чего зависит: size_curve.rs, costs.rs, costs_source.rs, costs_quote.rs (classify), dex_account.rs, venue_ticker.rs.
//! Настройки: нет.

use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use futures_util::future::join_all;
use rust_decimal::Decimal;

use crate::core::convert::Rates;
use crate::core::costs::{self, Calc, Live, Source};
use crate::core::dirctx::DirCtx;
use crate::core::engine::Core;
use crate::core::profit::{Verdict, decide_from};
use crate::core::size::{Curve, Fail, Point};
use crate::core::types::{Cost, Direction, Quote, Side};
use crate::core::{costs_quote, dex_account, ride_quote, ride_settled, venue_ticker};

use super::CoreCurve;

/// Чем подбор берёт котировки (см. шапку).
pub trait Kind: Send + 'static {
    type Curve<'a>: Curve<Data = Calc>;
    /// Кривая подбора из прежней. Ошибок нет.
    fn curve(c: CoreCurve<'_>) -> Self::Curve<'_>;
}

/// Прежний источник: кривая как есть.
pub struct Plain;

impl Kind for Plain {
    type Curve<'a> = CoreCurve<'a>;
    fn curve(c: CoreCurve<'_>) -> CoreCurve<'_> {
        c
    }
}

/// Расчёт кандидата: котировки точек — quote_for_size.
pub struct WithMemory;

impl Kind for WithMemory {
    type Curve<'a> = SizedCurve<'a>;
    fn curve(c: CoreCurve<'_>) -> SizedCurve<'_> {
        SizedCurve {
            c,
            plain: AtomicBool::new(false),
        }
    }
}

/// Расчёт под бюджет с прежним источником котировок (решение 103; тело — profit.rs decide_from): предпроверка, refit и все
/// прежние вызовы. Принимает и возвращает: как decide_from. Ошибок нет.
pub fn decide_capped(
    core: &Core,
    d: &Direction,
    mode: &crate::core::dry::Mode,
    cap: Option<Decimal>,
    want: Option<&mut crate::core::precheck_fast::Want>,
    pre: Option<Box<DirCtx>>,
    outer_from: Option<std::time::Instant>,
) -> impl Future<Output = Verdict> {
    decide_from::<Plain>(core, d, mode, cap, want, pre, outer_from)
}

/// Кривая подбора кандидата: та же CoreCurve, но котировки точек — quote_for_size.
pub struct SizedCurve<'a> {
    c: CoreCurve<'a>,
    /// Началась докупка: до конца подбора — прежний источник.
    plain: AtomicBool,
}

impl SizedCurve<'_> {
    /// Одна точка (общая для at и batch). Ошибки: Fail из costs::evaluate_capped.
    async fn eval(&self, qty: Decimal) -> Result<Point<Calc>, Fail> {
        let live = Live {
            core: self.c.core,
            src: self.c.src,
        };
        let src = Sizing {
            live,
            plain: &self.plain,
        };
        let c = costs::evaluate_capped(self.c.cx, qty, &src, self.c.budget).await?;
        Ok(super::point(qty, c))
    }
}

#[async_trait]
impl Curve for SizedCurve<'_> {
    type Data = Calc;

    async fn at(&mut self, qty: Decimal) -> Result<Point<Calc>, Fail> {
        self.eval(qty).await
    }

    async fn batch(&mut self, qtys: Vec<Decimal>) -> Vec<Result<Point<Calc>, Fail>> {
        let me = &*self;
        join_all(qtys.into_iter().map(|q| me.eval(q))).await
    }

    fn pct(data: &Calc) -> Option<Decimal> {
        <CoreCurve<'_> as Curve>::pct(data)
    }

    fn pct_base(data: &Calc) -> Option<Decimal> {
        <CoreCurve<'_> as Curve>::pct_base(data)
    }

    async fn breaks(
        &mut self,
        data: &Calc,
        max_qty: Decimal,
        limit: u32,
    ) -> (Vec<Decimal>, Vec<Decimal>) {
        self.c.breaks(data, max_qty, limit).await
    }
}

/// Источник точки подбора: котировка — quote_for_size, остальное — Live.
struct Sizing<'a> {
    live: Live<'a>,
    plain: &'a AtomicBool,
}

impl Sizing<'_> {
    /// Котировку берёт подбор сам (не докупка, не снимок, исход нашей продажи известен). Ошибок нет.
    fn own(&self, d: &Direction, sell: bool) -> bool {
        if self.live.src.is_some() || self.plain.load(Ordering::Relaxed) {
            return false;
        }
        if !ride_quote::idle(self.live.core, d) {
            self.plain.store(true, Ordering::Relaxed);
            return false;
        }
        !(sell && ride_settled::unsure(self.live.core, d).is_some())
    }

    /// Как costs_quote.rs fetch живой котировки, но методом quote_for_size. Ошибки: как там.
    async fn fetch(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        let core = self.live.core;
        let on_a = (&d.buy_on, Side::Buy);
        let (venue, side) = if sell { (&d.sell_on, Side::Sell) } else { on_a };
        let v = dex_account::venue_dir(&core.inner.deps, d, venue).await;
        let on = venue_ticker::on_venue(core, &d.asset, venue);
        let q = v.map_err(Fail::Stop)?.quote_for_size(&on, side, qty).await;
        let q = q.map_err(|e| costs_quote::classify(&venue.0, &e))?;
        Ok(venue_ticker::quote_back(core, &d.asset, venue, q))
    }
}

impl Source for Sizing<'_> {
    async fn quote(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        if self.own(d, sell) {
            return self.fetch(d, sell, qty).await;
        }
        Box::pin(self.live.quote(d, sell, qty)).await
    }

    async fn fillable(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Decimal, Fail> {
        self.live.fillable(d, sell, qty).await
    }

    fn worst(
        &self,
        d: &Direction,
        sell: bool,
        qty: Decimal,
        avg: Decimal,
    ) -> Result<Decimal, Fail> {
        self.live.worst(d, sell, qty, avg)
    }

    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.live.withdraw(cx, amount).await
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.live.ret(cx, amount).await
    }

    async fn rates(
        &self,
        cx: &DirCtx,
        coin: &str,
        price: Decimal,
        must: &[Cost],
    ) -> Result<Rates, Fail> {
        self.live.rates(cx, coin, price, must).await
    }
}
