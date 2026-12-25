//! Файл: venues/bsc_dex/rfq_active.rs
//! Что делает: аудит котировки Base и Ethereum 28.11.2026 (rest_18, E) — одно правило «у монеты активен источник книги /
//! RFQ» (Dexalot, Swaap, Renegade, AirSwap, Textile, 0x, Hashflow, Tokenlon, Native RFQ, Gladius, Raindex, Epsilon, Hanji, PancakeX,
//! Ryze, Fermi): цена такого источника — подписанная / индикативная заявка вне состояния пулов, поэтому эпоха котировки
//! (signal_epoch — повтор котировки), строгий верх курса (rate_bound) и быстрый путь количества (quote_fills) ей не
//! доверяют. Раньше список был свой в каждом из трёх мест venue.rs, и у signal_epoch он был короче.
//! Tristero в списке нет: он участвует только в финальной котировке (tristero/market.rs), быстрый путь ему не мешает.
//! Решение 642: active — прежнее правило, им живёт quote_fills (в том числе продажа); текст под сторожем
//! tests/size_memory_path_642.rs. of_coin — по монете: иначе один включённый PancakeX закрывал бы отсев и память всем монетам
//! площадки. by_mode — для отсева и эпохи сигнала: по монете при dex.size_quote_memory = on, иначе прежнее правило.
//! Решение 680: новый источник, который на котировке вне финала ходит наружу, обязан быть в этом списке — иначе
//! quote_local (venue.rs) ответит «местная», и ядро поведёт две котировки одновременно (core/ride_pair.rs).
//! Кто вызывает: venue.rs (quote_fills, quote_local — active; signal_epoch, rate_bound — by_mode), quote/size_memory/mod.rs (of_coin).
//! От чего зависит: dexalot, airswap, textile, zeroex, hashflow, tokenlon, native_rfq, gladius, raindex, epsilon, hanji,
//! ryze, fermi (их available / active / has / enabled / offers), quote/size_memory (mode), parts.rs.
//! Настройки: pancakex.trading и настройки самих источников (через их функции).

use crate::core::types::{Asset, Side};

use super::parts::Parts;
use super::quote::size_memory::{self, Mode};

/// Что делает: активен ли у монеты хоть один источник книги / RFQ. Принимает: части адаптера, монету, сторону (None —
/// любая из двух: эпоха котировки общая для сторон). Возвращает: да / нет. Ошибок нет.
pub(super) fn active(p: &Parts, asset: &Asset, side: Option<Side>) -> bool {
    let sides = match side {
        Some(s) => vec![s],
        None => vec![Side::Buy, Side::Sell],
    };
    let by_side = |s: Side| {
        super::tokenlon::routing::available(p, asset, s)
            || super::native_rfq::routing::available(p, asset, s)
            || super::gladius::routing::available(p, asset, s)
            || super::raindex::routing::available(p, asset, s)
    };
    super::dexalot::routing::available(p, asset)
        || super::rfq_api::available(p, super::rfq_api::Kind::Swaap, asset)
        || super::rfq_api::available(p, super::rfq_api::Kind::Renegade, asset)
        || super::airswap::routing::available(p)
        || p.textile.has(asset)
        || p.zeroex.has(asset)
        || super::hashflow::enabled(&p.ctx)
        || sides.into_iter().any(by_side)
        || super::epsilon::routing::available(p, asset)
        || super::hanji::routing::active(p)
        || p.ctx.flag("pancakex.trading").unwrap_or(false)
        || super::ryze::routing::active(p)
        || super::fermi::routing::active(p)
}

/// Что делает: решение 642 — правило отсева и эпохи сигнала: при dex.size_quote_memory = on — по монете (of_coin), иначе
/// прежнее (active). На путь ордера не попадает. Принимает, возвращает: как active. Ошибок нет.
pub(super) fn by_mode(p: &Parts, asset: &Asset, side: Option<Side>) -> bool {
    match size_memory::mode(&p.ctx) {
        Some(Mode::On) => of_coin(p, asset, side),
        _ => active(p, asset, side),
    }
}

/// Что делает: решение 642 — как active, но Hashflow, PancakeX и Fermi активны, только если торгуют эту монету к расчётной
/// (их же первая проверка в consider). AirSwap, Hanji, Ryze — по включённому источнику: признака монеты без запроса у них
/// нет. Новый источник добавляется в обе функции. Принимает, возвращает: как active. Ошибок нет.
pub(super) fn of_coin(p: &Parts, asset: &Asset, side: Option<Side>) -> bool {
    let by_side = |s: Side| {
        super::tokenlon::routing::available(p, asset, s)
            || super::native_rfq::routing::available(p, asset, s)
            || super::gladius::routing::available(p, asset, s)
            || super::raindex::routing::available(p, asset, s)
            || super::hashflow::offers::offers(p, asset, s)
            || super::pancakex::offers(p, asset, s)
            || super::fermi::routing::offers(p, asset, s)
    };
    let sides = side.map_or(vec![Side::Buy, Side::Sell], |s| vec![s]);
    super::dexalot::routing::available(p, asset)
        || super::rfq_api::available(p, super::rfq_api::Kind::Swaap, asset)
        || super::rfq_api::available(p, super::rfq_api::Kind::Renegade, asset)
        || super::airswap::routing::available(p)
        || p.textile.has(asset)
        || p.zeroex.has(asset)
        || sides.into_iter().any(by_side)
        || super::epsilon::routing::available(p, asset)
        || super::hanji::routing::active(p)
        || super::ryze::routing::active(p)
}

#[cfg(test)]
#[path = "rfq_active_tests.rs"]
mod tests;
