//! Файл: core/size_source.rs (модуль size_curve::size_source)
//! Что делает: решение 642 — чем подбор объёма берёт котировки сторон. Выбор — параметр типа, проверок при работе нет:
//! - Plain — прежняя кривая CoreCurve с источником costs::Live: предпроверка, refit, теневой расчёт, экран;
//! - WithMemory — расчёт кандидата (core/size_topup.rs): границы объёма по правилам и проверка убытка (644, apply, rules, loss); источник точки — size_point.rs Sizing, котировка и доля глубины —
//!   методами контракта для подбора. Финальная котировка кандидата — не кривая (profit.rs final_calc), её это не касается.
//!
//! Кто вызывает: core/profit.rs (decide_from), core/size_topup.rs (WithMemory); decide_capped — все прежние вызовы.
//! От чего зависит: size_curve.rs, size_point.rs, costs.rs, costs_source.rs.
//! Настройки: size.bounds_by_rules (через size_rules.rs), size.loss_check (через size_loss_run.rs).

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use async_trait::async_trait;
use futures_util::future::join_all;
use rust_decimal::Decimal;

use crate::core::costs::{self, Calc, Live};
use crate::core::dirctx::DirCtx;
use crate::core::engine::Core;
use crate::core::profit::{Verdict, decide_from};
use crate::core::size::{Curve, Fail, Params, Point};
use crate::core::size_loss::Witness;
use crate::core::size_loss_run::Loss;
use crate::core::size_rules::{self, Rule};
use crate::core::types::Direction;
use crate::core::{ride_quote, size_extra, size_loss_judge, size_loss_run, size_rule_note};
use crate::settings::store::Store;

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
    /// Части подбора из настроек (size_extra.rs apply). Принимает: как она. Ошибок нет.
    fn apply(s: &Store, p: &mut Params, min: (Decimal, Decimal), from: Option<Instant>) {
        size_extra::apply(s, p, min, from);
    }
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
    /// Ещё границы по правилам и короткая проверка убытка (решение 644): предпроверка и refit (Plain) их не видят.
    fn apply(s: &Store, p: &mut Params, min: (Decimal, Decimal), from: Option<Instant>) {
        size_extra::apply(s, p, min, from);
        p.ext.by_rules = size_rules::on(s);
        p.ext.loss = size_loss_run::active();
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
    outer_from: Option<Instant>,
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

    /// Решение 644: проба по правилам, без котировки DEX; при докупке (ride_quote.rs idle) — нет. Ошибок нет.
    async fn rules(&mut self, qty: Decimal, budget: Decimal, full: Option<&Calc>) -> Option<Rule> {
        let (core, cx) = (self.c.core, self.c.cx);
        if self.c.src.is_some() || !ride_quote::idle(core, &cx.dir) {
            return None;
        }
        size_rule_note::tick(core);
        let live = Live { core, src: None };
        size_rules::check(cx, qty, &live, budget, full).await
    }

    /// Решение 644 (Б): короткая проверка убытка. Ошибок нет.
    async fn loss(&mut self, seen: &[&Calc], end: Decimal, min: (Decimal, Decimal)) -> Loss {
        size_loss_judge::judge(self.c.core, self.c.cx, seen, end, min).await
    }

    fn witness(data: &Calc, sells: bool) -> Option<Witness> {
        Witness::of(data, sells)
    }
}
