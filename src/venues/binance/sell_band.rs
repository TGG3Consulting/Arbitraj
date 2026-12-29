//! Файл: venues/binance/sell_band.rs
//! Что делает: решение 662 — граница продажи Binance для ручных кнопок (контракт sell_band, решение 521). Лимитная граница —
//! коридор PERCENT_PRICE* (price_band.rs), как раньше. Правило исполнения PRICE_RANGE ордер не отклоняет, а снимает то, что
//! исполнилось бы вне диапазона: кнопку оно останавливает, только если вне диапазона уже лучший покупатель (не исполнится
//! ничего). Частично исполнимую продажу не запрещает; рыночная граница показывает, сколько исполнится.
//! Кто вызывает: mod.rs (контракт sell_band; ядро — только core/sell_band.rs, по нажатию человека).
//! От чего зависит: price_band.rs (now), exec_rules.rs, symbols.rs, ctx.rs, gateway/sell_band.rs, venues/market_cap.rs (Top).
//! Настройки: venue.symbols_stale_s (свежесть правил — exec_rules.rs).
//!
//! Официально: https://github.com/binance/binance-spot-api-docs/blob/master/faqs/price_range_execution_rules.md; фильтры и референсная
//! цена — ссылки в price_band.rs.

use rust_decimal::Decimal;

use crate::core::types::Pair;
use crate::gateway::errors::GatewayResult;
use crate::gateway::price_band::tighter_min;
use crate::gateway::sell_band::SellBand;
use crate::venues::market_cap::Top;

use super::ctx::Ctx;
use super::price_band;
use super::symbols::Symbols;

/// Что делает: коридор продажи пары сейчас; запросов столько же, сколько у price_band.rs. Принимает: окружение, справочник,
/// пару, лучшие цены из памяти. Возвращает: None — фильтров коридора у пары нет (как раньше); Some — границы.
/// Ошибки: как у price_band::read.
pub async fn read(
    ctx: &Ctx,
    symbols: &Symbols,
    on: &Pair,
    top: Top,
) -> GatewayResult<Option<SellBand>> {
    let Some(now) = price_band::now(ctx, symbols, on).await? else {
        return Ok(None);
    };
    let rule = symbols.exec.get(ctx, &now.symbol);
    let range = rule
        .zip(now.reference)
        .and_then(|(r, price)| r.at(Some(price), String::new()).sell_min);
    Ok(Some(with_range(
        SellBand::from_limit(now.band),
        range,
        top.bid,
    )))
}

/// Что делает: добавляет к границам фильтров нижнюю границу PRICE_RANGE (раздел — в шапке). Принимает: границы фильтров,
/// границу диапазона (None — правила или референсной цены нет), лучшего покупателя. Возвращает: границы. Ошибок нет.
pub fn with_range(mut b: SellBand, range: Option<Decimal>, best: Option<Decimal>) -> SellBand {
    let Some(min) = range else { return b };
    if best.is_some_and(|p| p < min) {
        b.limit_min = tighter_min(b.limit_min, Some(min));
    }
    b.market_min = Some(min);
    b.note = format!(
        "{}, PRICE_RANGE — исполнение не ниже {}",
        b.note,
        min.normalize()
    );
    b
}
