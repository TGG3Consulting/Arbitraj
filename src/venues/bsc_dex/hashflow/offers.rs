//! Файл: venues/bsc_dex/hashflow/offers.rs
//! Что делает: решение 642 — есть ли у Hashflow пара этой монеты к расчётной в книге уровней: та же проверка (pair), что
//! первой делает котировка (routing.rs indicative), и любой уровень пары, без оглядки на объём.
//! Кто вызывает: rfq_active.rs (of_coin).
//! От чего зависит: hashflow/{routing, market}.rs.
//! Настройки: hashflow.trading и настройки источника (через enabled и pair).

use crate::core::types::{Asset, Side};
use crate::venues::bsc_dex::parts::Parts;

/// Торгует ли Hashflow монету на этой стороне. Ошибок нет.
pub(in crate::venues::bsc_dex) fn offers(p: &Parts, asset: &Asset, side: Side) -> bool {
    super::enabled(&p.ctx)
        && super::routing::pair(p, asset, side)
            .is_some_and(|(_, _, _, input, output, book)| book.covers(input, output))
}
