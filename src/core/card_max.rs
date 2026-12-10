//! Файл: core/card_max.rs
//! Что делает: максимальный объём и максимальная прибыль карточки сигнала (решение 74) на живых данных ядра: та же
//! кривая полного расчёта (size_curve.rs → costs.rs, все затраты), что и у сделки, но без бюджета — до верхнего
//! предела поиска card.max_search_usdt; пороги — money.min_profit_usd и money.min_profit_pct (как у сделки, profit.rs).
//! Поиск ограничен тем, что ядро видит: загруженными уровнями стакана (venue.depth_levels) и прочитанной картой пула
//! (котировка DEX) — причина края — в MaxVolume.limit.
//! Денежный круг (settlement_market::mixed) — своей моделью: settlement_max.rs card (та же модель, что сигнал и сделка).
//! Кто вызывает: core/card.rs.
//! От чего зависит: size_max.rs, size_curve.rs, dirctx.rs, costs.rs, settings.
//! Решение 242: пороги — с областью «площадка + тип направления» (venue_dir.rs), как у сделки.
//! Настройки: card.max_search_usdt, money.min_profit_usd, money.min_profit_pct, size.* (через size_curve::params).

use rust_decimal::Decimal;

use crate::core::types::Side;
use crate::settings::read::At;

use super::costs::Calc;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::size_curve::{CoreCurve, params};
use super::size_max::{MaxVolume, max_volume};

/// Что делает: поиск без бюджета для прошедшего кандидата.
/// Принимает: ядро, расчёт на бюджете (его объём — заведомо проходящий). Возвращает: MaxVolume.
/// Ошибки: текст — не задан card.max_search_usdt или порог, контекст направления, расчёт невозможен.
pub async fn compute(core: &Core, calc: &Calc) -> Result<MaxVolume, String> {
    let s = &core.inner.deps.settings;
    let g = |name: &str| s.decimal(name, At::default()).map_err(|e| e.message);
    let d = &calc.direction;
    // Живой бот 29.11.2026 (VVV bingx → base_dex): денежный круг — моделью круга (settlement_max.rs), как его сигнал и
    // сделка; DirCtx::build у круга отказывает («Разные валюты площадок…»).
    if super::settlement_market::mixed(core, d) {
        return Box::pin(super::settlement_max::card(core, calc)).await;
    }
    let cap = g("card.max_search_usdt")?;
    // Решение 242: пороги — как у сделки (площадка + тип направления, иначе вся система).
    let (min_usd, min_pct) = super::venue_dir::thresholds(s, super::venue_dir::of(core, d))?;
    let cx = DirCtx::build(core, d)?;
    let price = crate::market_rd!(core.inner.market)
        .best(&d.buy_on, &cx.a.ticker, Side::Buy)
        .filter(|p| !p.is_zero())
        .unwrap_or(calc.buy_avg);
    if price.is_zero() {
        return Err("нет цены покупки на A".into());
    }
    let p = params(core, &cx, cap, price, None)?;
    let mut curve = CoreCurve {
        core,
        cx: &cx,
        src: None,
        budget: None,
    };
    max_volume(&mut curve, &p, calc.qty, |pt| {
        passes(&pt.data, min_usd, min_pct)
    })
    .await
    .map_err(|e| e.to_string())
}

/// Проходит ли расчёт пороги прибыли (как profit.rs). Ошибок нет.
pub fn passes(c: &Calc, min_usd: Decimal, min_pct: Decimal) -> bool {
    c.profit_usd >= min_usd && c.profit_pct >= min_pct
}
