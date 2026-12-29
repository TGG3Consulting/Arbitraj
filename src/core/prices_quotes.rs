//! Файл: core/prices_quotes.rs
//! Что делает: котировки обеих сторон направления (вынесено из prices.rs решением 622 без изменений): quotes — на
//! заданный объём, tick_quotes — на тике (сторона DEX — из памяти, side_quote.rs).
//! Кто вызывает: core/prices.rs.
//! От чего зависит: ask.rs, dex_account.rs, venue_ticker.rs, settlement_unit.rs, side_quote.rs, no_price.rs.
//! Настройки: нет (signal.dex_quote_cache_ms — side_quote.rs).

use rust_decimal::Decimal;

use crate::core::types::{Direction, Quote, Side, VenueId};

use super::ask::Ask;
use super::engine::Core;
use super::no_price::NoPriceReason;
use super::pass_quote::PassQuotes;
use super::settlement_unit::{self, UnitRatio};

/// Котировки обеих сторон направления на объём qty.
/// Принимает: зависимости, направление, объём. Возвращает: (покупка на A, продажа на B).
/// Ошибки: текст причины (площадка не подключена, нет данных, данные устарели).
pub async fn quotes(core: &Core, dir: &Direction, qty: Decimal) -> Result<(Quote, Quote), String> {
    // Решение 132: DEX — кошелёк строки маппинга направления.
    let deps = &core.inner.deps;
    let a = super::dex_account::venue_dir(deps, dir, &dir.buy_on).await?;
    let b = super::dex_account::venue_dir(deps, dir, &dir.sell_on).await?;
    // Решение 211: каждой площадке — её тикер монеты; ответы — обратно в монету ядра.
    let vt = |v: &VenueId| super::venue_ticker::on_venue(core, &dir.asset, v);
    let ask_a = Ask::of(a.as_ref(), vt(&dir.buy_on), dir, false);
    let ask_b = Ask::of(b.as_ref(), vt(&dir.sell_on), dir, true);
    let sell_qty = settlement_unit::ratio(core, dir)?.to_sell(qty)?;
    let (qa, qb) = tokio::join!(
        ask_a.price(Side::Buy, qty),
        ask_b.price(Side::Sell, sell_qty)
    );
    let qa = qa.map_err(|e| format!("{}: {}", dir.buy_on.0, e.message))?;
    let qb = qb.map_err(|e| format!("{}: {}", dir.sell_on.0, e.message))?;
    let back = |v: &VenueId, q| super::venue_ticker::quote_back(core, &dir.asset, v, q);
    Ok((back(&dir.buy_on, qa), back(&dir.sell_on, qb)))
}

/// Котировки обеих сторон на тике: сторона DEX — из памяти, если годится (решение 109), или из котировок этого прохода (`seen`, решение 770).
/// Ошибки: как у quotes.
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
