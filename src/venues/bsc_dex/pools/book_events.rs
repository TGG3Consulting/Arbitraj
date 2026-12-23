//! Файл: venues/bsc_dex/pools/book_events.rs
//! Что делает: решение 585 ч. 4 (группа 1) — события книг ончейн Clober V1 / Lighter V1 / Mangrove: темы, по которым
//! пул перечитывается (заявка поставлена / взята / отменена — книга = функция блока, частичной правки нет), и событие
//! исполнения своего рынка для сверки пробы (check/emitter.rs): Clober TakeOrder, Lighter Swap, Mangrove OfferSuccess
//! с olKeyHash одной из сторон пары (keccak256(abi.encode(outbound, inbound, tickSpacing)) — MgvLib.sol OLKey.hash).
//! Ещё — развилка чтения и проверки кандидата по виду (load, verify).
//! Кто вызывает: pools/load.rs, pools/verify_stable_u.rs, pools/events.rs (liquidity_topics, apply), check/emitter.rs (taken), pools/universe_wake_topics.rs.
//! От чего зависит: pools/{clober_v1, lighter_v1, mangrove, family_variant}.rs, core/types/book_levels.rs.
use alloy_primitives::{Address, B256, U256, keccak256};
use serde_json::Value;

use super::super::ctx::Ctx;
use super::verify::{Candidate, Verdict};
use crate::gateway::errors::GatewayResult;

use super::super::check::simulate::SimLog;
use super::families::Family;
use super::family_variant::Variant;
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

/// Чтение книги вида на блоке (pools/load.rs). Ошибки: NotApplicable — вид не книга; как у чтения вида.
pub async fn load(ctx: &Ctx, f: &Family, m: Address, pair: (Address, Address), at: &Value) -> GatewayResult<LevelBook> {
    match f.variant {
        Variant::CloberV1 => super::clober_v1::load(ctx, f, m, pair, at).await,
        Variant::LighterV1 => super::lighter_v1::load(ctx, f, m, pair, at).await,
        Variant::Mangrove => super::mangrove::load(ctx, f, m, pair, at).await,
        _ => Err(super::book_read::bad(ctx, f.id)),
    }
}

/// Состояние пула-книги на блоке `block` для load.rs state (Loaded без тиков). Ошибки: как load.
pub(super) async fn loaded(ctx: &Ctx, f: &Family, m: Address, pair: (Address, Address), block: u64) -> GatewayResult<super::load::Loaded> {
    let at = super::nami::block(ctx, &super::super::node::call::block_tag(block)).await?;
    let b = Box::pin(load(ctx, f, m, pair, &at)).await?;
    Ok(super::load::Loaded { state: crate::core::types::PoolState::Levels(Box::new(b)), ticks: None, bins: None, fee_pips: None })
}

/// Настройки, без которых вид книги не подключается (families.rs required): роли рынка, пачка, модуль шага; Lighter и
/// Mangrove — ещё dex.quoter (роутер Lighter / MgvReader). Ошибок нет.
pub fn required(v: Variant) -> Vec<&'static str> {
    let mut list = vec!["dex.factory", "dex.factory_runtime_hash", "dex.load_batch", "dex.router", "dex.module_runtime_hashes"];
    if v != Variant::CloberV1 {
        list.extend(["dex.quoter", "dex.quoter_runtime_hash"]);
    }
    list
}

/// Проверка кандидата книги (pools/verify_stable_u.rs). Ошибок нет.
pub async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    match c.family.variant {
        Variant::CloberV1 => super::clober_v1::verify(ctx, c).await,
        Variant::LighterV1 => super::lighter_v1::verify(ctx, c).await,
        _ => super::mangrove::verify(ctx, c).await,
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
