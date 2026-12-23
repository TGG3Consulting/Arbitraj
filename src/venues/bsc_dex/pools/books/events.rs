//! Файл: venues/bsc_dex/pools/books/events.rs
//! Что делает: решение 585 ч. 4 (группа 1) — события книг ончейн Clober V1 / Lighter V1 / Mangrove: темы, по которым
//! пул перечитывается (заявка поставлена / взята / отменена — книга = функция блока, частичной правки нет), и событие
//! исполнения своего рынка для сверки пробы (check/emitter.rs): Clober TakeOrder, Lighter Swap, Mangrove OfferSuccess
//! с olKeyHash одной из сторон пары (keccak256(abi.encode(outbound, inbound, tickSpacing)) — MgvLib.sol OLKey.hash).
//!
//! Кто вызывает: pools/events.rs, pools/events_topics.rs, check/emitter.rs (taken), pools/universe_wake_topics.rs.
//! От чего зависит: pools/{clober_v1, lighter_v1, mangrove, family_variant}.rs, core/types/book_levels.rs.
use alloy_primitives::{Address, B256, U256, keccak256};

use super::super::super::check::simulate::SimLog;
use super::super::families::Family;
use super::super::family_variant::Variant;
use crate::core::types::book_levels::{LevelBook, Rule};

/// Темы событий книги вида. None — вид не книга. Ошибок нет.
pub fn topics(f: &Family) -> Option<Vec<B256>> {
    match f.variant {
        Variant::CloberV1 => Some(super::clober_v1::topics()),
        Variant::LighterV1 => Some(super::lighter_v1::topics()),
        Variant::Mangrove => Some(super::mangrove::topics()),
        _ => None,
    }
}

/// Лог — исполнение на рынке книги `b` (сверка пробы). Ошибок нет.
pub fn taken(b: &LevelBook, log: &SimLog) -> bool {
    let t0 = log.topics.first().copied();
    if log.address != b.market {
        return false;
    }
    match &b.rule {
        Rule::Clober { .. } => t0 == super::clober_v1::topics().get(1).copied(),
        Rule::Lighter { .. } => t0 == super::lighter_v1::topics().get(2).copied(),
        Rule::Mangrove { tick_spacing, .. } => {
            let hash = |out: Address, inp: Address| {
                keccak256([out.into_word().0, inp.into_word().0, U256::from(*tick_spacing).to_be_bytes::<32>()].concat())
            };
            t0 == Some(super::mangrove::success_topic())
                && log.topics.get(1).is_some_and(|k| *k == hash(b.tokens[1], b.tokens[0]) || *k == hash(b.tokens[0], b.tokens[1]))
        }
    }
}
