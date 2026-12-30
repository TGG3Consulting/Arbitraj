//! Файл: core/prices_quotes.rs
//! Что делает: котировки обеих сторон направления (вынесено из prices.rs решением 622): tick_quotes — на
//! тике (сторона DEX — из памяти, side_quote.rs).
//! Кто вызывает: core/prices.rs.
//! От чего зависит: settlement_unit.rs, side_quote.rs, pass_quote.rs, no_price.rs.
//! Настройки: нет (signal.dex_quote_cache_ms — side_quote.rs).

use rust_decimal::Decimal;

use crate::core::types::{Direction, Quote, Side};

use super::engine::Core;
use super::no_price::NoPriceReason;
use super::pass_quote::PassQuotes;
use super::settlement_unit::UnitRatio;

/// Котировки обеих сторон на тике: сторона DEX — из памяти, если годится (решение 109), или из котировок этого прохода (`seen`, решение 770).
/// Ошибки: причина «нет цены» (площадка не подключена, нет данных, данные устарели).
pub(super) async fn tick_quotes(
    core: &Core,
    dir: &Direction,
    qty: Decimal,
    units: UnitRatio,
    seen: Option<&PassQuotes>,
) -> Result<(Quote, Quote), NoPriceReason> {
    let sell_qty = units.to_sell(qty)?;
    let (qa, qb) = tokio::join!(
        super::side_quote::side_quote(core, dir, Side::Buy, qty, seen),
        super::side_quote::side_quote(core, dir, Side::Sell, sell_qty, seen)
    );
    Ok((qa?, qb?))
}
