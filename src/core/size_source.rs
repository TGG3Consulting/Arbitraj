//! Файл: core/size_source.rs (модуль size_curve::size_source)
//! Что делает: решение 642 — чем подбор объёма берёт котировки сторон. Выбор — параметр типа, проверок при работе нет:
//! - Plain — прежняя кривая CoreCurve с источником costs::Live: предпроверка, refit, теневой расчёт, экран;
//! - WithMemory — расчёт кандидата (core/size_topup.rs): источник точки — size_point.rs Sizing, котировка и доля глубины —
//!   методами контракта для подбора. Финальная котировка кандидата — не кривая (profit.rs final_calc), её это не касается.
//!
//! Кто вызывает: core/profit.rs (decide_from), core/size_topup.rs (WithMemory); decide_capped — все прежние вызовы.
//! От чего зависит: size_curve.rs, size_point.rs, costs.rs, costs_source.rs.
//! Настройки: нет.

use std::sync::atomic::AtomicBool;

use async_trait::async_trait;
use futures_util::future::join_all;
use rust_decimal::Decimal;

use crate::core::costs::{self, Calc, Live};
use crate::core::dirctx::DirCtx;
use crate::core::engine::Core;
use crate::core::profit::{Verdict, decide_from};
use crate::core::size::{Curve, Fail, Point};
use crate::core::size_rules::Rule;
use crate::core::types::Direction;

use super::CoreCurve;

/// Источник точки подбора с памятью.
#[path = "size_point.rs"]
mod size_point;
use size_point::Sizing;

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

/// Расчёт кандидата: счёт точек — с памятью подбора (size_point.rs).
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

/// Кривая подбора кандидата: та же CoreCurve, но источник точек — Sizing.
pub struct SizedCurve<'a> {
    c: CoreCurve<'a>,
    /// Точка посчитана прежним источником: до конца подбора — только он (size_point.rs).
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

    /// Решение 644: проба по правилам DEX не спрашивает — та же, что у прежней кривой. Ошибок нет.
    async fn rules(&mut self, qty: Decimal, budget: Decimal, full: Option<&Calc>) -> Option<Rule> {
        self.c.rules(qty, budget, full).await
    }
}
