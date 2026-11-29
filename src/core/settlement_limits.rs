//! Файл: core/settlement_limits.rs
//! Что делает: предпроверка денежного круга (settlement_market::mixed) — те же пределы, что у обычной сделки BSC
//! (дополнение арбитра к аудиту ядра Base, 28.11.2026). Раньше контекст предпроверки (price_band::context,
//! precheck_dex_cut::replan, refit::plan) собирался DirCtx::build — у круга он не собирается («Разные валюты
//! площадок…»), и ценовой коридор биржи (решение 392, band_a / band_b) и предел продажи по симуляции (решение 380,
//! sell_max) терялись: модель круга (settlement_model.rs) строит свой контекст на каждый объём с band_a = None.
//! Теперь: ctx — контекст направления любого вида (круг — DirCtx::for_settlement); Limits — пределы предпроверки,
//! которые модель круга кладёт в свой контекст на каждом объёме (как у обычного расчёта — через DirCtx).
//! Кто вызывает: core/price_band.rs (context), core/precheck_dex_cut.rs (replan), core/refit.rs (plan),
//! core/settlement_entry.rs (decide), core/settlement_model.rs (model).
//! От чего зависит: dirctx.rs, settlement_market.rs (mixed), gateway/price_band.rs (PriceBand).
//! Настройки: нет своих.

use rust_decimal::Decimal;

use crate::core::types::Direction;
use crate::gateway::price_band::PriceBand;

use super::dirctx::DirCtx;
use super::engine::Core;

/// Что делает: контекст направления для предпроверки: денежный круг — DirCtx::for_settlement, иначе DirCtx::build.
/// Принимает: ядро, направление. Возвращает: контекст. Ошибки: как у сборки контекста.
pub fn ctx(core: &Core, d: &Direction) -> Result<DirCtx, String> {
    if super::settlement_market::mixed(core, d) {
        DirCtx::for_settlement(core, d)
    } else {
        DirCtx::build(core, d)
    }
}

/// Пределы предпроверки, которые переносятся в контекст модели круга: коридор цены A и B (решение 392) и предел
/// продажи по симуляции (решение 380).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    pub band_a: Option<Box<PriceBand>>,
    pub band_b: Option<Box<PriceBand>>,
    pub sell_max: Option<Decimal>,
}

impl Limits {
    /// Что делает: пределы из контекста предпроверки. Принимает: контекст. Ошибок нет.
    pub fn of(cx: &DirCtx) -> Self {
        Limits {
            band_a: cx.band_a.clone(),
            band_b: cx.band_b.clone(),
            sell_max: cx.sell_max,
        }
    }

    /// Что делает: кладёт пределы в контекст (заданные заменяют пустые; предел продажи — меньший из двух).
    /// Принимает: контекст. Ошибок нет.
    pub fn apply(&self, cx: &mut DirCtx) {
        self.apply_to(&mut cx.band_a, &mut cx.band_b, &mut cx.sell_max);
    }

    /// Что делает: то же по полям (коридор A, коридор B, предел продажи). Ошибок нет.
    pub fn apply_to(
        &self,
        band_a: &mut Option<Box<PriceBand>>,
        band_b: &mut Option<Box<PriceBand>>,
        sell_max: &mut Option<Decimal>,
    ) {
        if self.band_a.is_some() {
            band_a.clone_from(&self.band_a);
        }
        if self.band_b.is_some() {
            band_b.clone_from(&self.band_b);
        }
        if let Some(m) = self.sell_max {
            *sell_max = Some(sell_max.map_or(m, |x| x.min(m)));
        }
    }
}

#[cfg(test)]
#[path = "settlement_limits_tests.rs"]
mod tests;
