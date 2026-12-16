//! Файл: venues/bsc_dex/check/quoter_batch_rules.rs
//! Что делает: задача settle-base-verify — чистые правила пачки сверки (check/quoter_batch.rs, вынесено по размеру):
//! белый список видов для сверки по памяти (memory_kind — правила и причины в шапке quoter_batch.rs), фильтры
//! eth_getLogs пачки (filters), логи ответа (Hit, hits) и доказанные пулы (proven_by).
//! Кто вызывает: check/quoter_batch.rs; тесты (tests/quoter_batch_verify/mod.rs).
//! От чего зависит: check/memory_proof_rules.rs (own), node/subs.rs, pools/{events, per_block, fee_fresh, fee_override,
//! hooks, registry, v2_router_fee}.rs.
//! Настройки: dex.v2_fee_source [DEX] (только чтение — pools/v2_router_fee.rs source, решение 560: одна функция на
//! всех, кто спрашивает «источник fixed ли»).
//!
//! eth_getLogs(filter: address, topics) — execution-apis
//! https://github.com/ethereum/execution-apis/tree/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth

use std::collections::{BTreeMap, HashMap};

use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256};
use serde_json::Value;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::node::subs;
use super::super::pools::families::Proto;
use super::super::pools::family_variant::Variant;
use super::super::pools::hooks::DYNAMIC_FEE_FLAG;
use super::super::pools::registry::Entry;
use super::super::pools::v2_router_fee::{Source, source};
use super::super::pools::{events, fee_fresh, fee_override, per_block};
use super::memory_proof_rules;

/// Белый список видов для сверки по памяти (см. шапку). Принимает: окружение, запись. Ошибок нет.
pub fn memory_kind(ctx: &Ctx, e: &Entry) -> bool {
    let f = e.family;
    if f.variant != Variant::Base
        || !memory_proof_rules::own(e)
        || per_block::touched(f)
        || per_block::integral_light(f)
    {
        return false;
    }
    match (f.proto, &e.pool.reference) {
        (Proto::V2, PoolRef::Contract(_)) => source(ctx, f) == Source::Fixed,
        (Proto::UniswapV3 | Proto::PancakeV3, PoolRef::Contract(_)) => {
            !fee_fresh::on(ctx, f) && !fee_override::on(ctx, f)
        }
        (Proto::UniswapV4 | Proto::InfinityCl, PoolRef::Singleton { .. }) => e
            .key
            .as_ref()
            .is_some_and(|k| k.hooks().is_zero() && k.fee() != DYNAMIC_FEE_FLAG),
        _ => false,
    }
}

/// Фильтры eth_getLogs пачки без блоков (чистая): пулы-контракты — один фильтр по адресам; Singleton — по фильтру на
/// менеджер (PoolId в topics[1]); topics[0] — объединение событий подписки видов группы. Ошибок нет.
pub fn filters(list: &[&Entry]) -> Vec<Value> {
    let mut addrs: (Vec<Address>, Vec<B256>) = (Vec::new(), Vec::new());
    let mut managers: BTreeMap<Address, (Vec<B256>, Vec<B256>)> = BTreeMap::new();
    let add = |to: &mut Vec<B256>, e: &Entry| {
        for t in events::topics(e.family) {
            if !to.contains(&t) {
                to.push(t);
            }
        }
    };
    for e in list {
        match &e.pool.reference {
            PoolRef::Singleton { manager, id } => {
                let g = managers.entry(*manager).or_default();
                g.0.push(*id);
                add(&mut g.1, e);
            }
            r => {
                addrs.0.push(r.address());
                add(&mut addrs.1, e);
            }
        }
    }
    let mut out = Vec::new();
    if !addrs.0.is_empty() {
        out.push(subs::by_address(&addrs.0, &addrs.1));
    }
    for (m, (ids, topics)) in managers {
        out.push(subs::by_pool_id(m, &ids, &topics));
    }
    out
}

/// Лог узла для доказательства: адрес, topics[1] (PoolId у менеджера), позиция, отменён ли реоргом.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub address: Address,
    pub topic1: Option<B256>,
    pub block: Option<u64>,
    pub index: Option<u64>,
    pub removed: bool,
}

/// Логи ответа eth_getLogs → Hit. Ошибок нет.
pub fn hits(logs: &[Log]) -> Vec<Hit> {
    logs.iter()
        .map(|l| Hit {
            address: l.address(),
            topic1: l.topics().get(1).copied(),
            block: l.block_number,
            index: l.log_index,
            removed: l.removed,
        })
        .collect()
}

/// Лог относится к пулу записи (контракт — адрес; Singleton — менеджер и PoolId в topics[1]). Ошибок нет.
fn of_pool(e: &Entry, h: &Hit) -> bool {
    match &e.pool.reference {
        PoolRef::Singleton { manager, id } => h.address == *manager && h.topic1 == Some(*id),
        r => h.address == r.address(),
    }
}

/// Доказанные пулы по логам узла (чистая): нет лога пула после позиции памяти (лог без позиции — не доказан;
/// отменённый реоргом — не в счёт). Принимает: записи, логи. Возвращает: ссылка → позиция памяти. Ошибок нет.
pub fn proven_by(list: &[&Entry], logs: &[Hit]) -> HashMap<PoolRef, (u64, Option<u64>)> {
    list.iter()
        .filter(|e| {
            !logs
                .iter()
                .filter(|h| !h.removed && of_pool(e, h))
                .any(|h| match (h.block, h.index) {
                    (Some(b), Some(i)) => !e.has_applied(b, i),
                    _ => true,
                })
        })
        .map(|e| (e.pool.reference.clone(), (e.synced_block, e.synced_log)))
        .collect()
}
