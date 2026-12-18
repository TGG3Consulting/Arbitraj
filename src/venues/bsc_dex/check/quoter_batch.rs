//! Файл: venues/bsc_dex/check/quoter_batch.rs
//! Что делает: задача settle-base-verify — пачка пулов сверки с квотером (check/quoter_cycle.rs, пачка — не больше
//! dex.quoter_parallel) получает ОДНУ голову H (один eth_blockNumber на пачку) и ОДНО доказательство «у пула нет
//! событий после памяти»: eth_getLogs за [наименьший synced_block пачки, H] — один запрос на группу фильтра (адреса
//! пулов; PoolId у каждого менеджера), topics — события подписки видов группы (pools/events.rs topics).
//! Пул «доказан» (`Batch::memory`), когда: вид в белом списке `memory_kind` и ни один лог узла по нему не лежит после
//! позиции памяти (Entry::has_applied; лог без позиции — не доказан). Тогда состояние памяти = состояние сети на H, и
//! check/quoter_one.rs сверяет квотер на H с математикой ПО ПАМЯТИ без полного перечитывания пула; принимается только
//! итог «прошла», любой другой — повтор прежним путём (полное чтение на том же H).
//! Белый список (memory_kind) — только виды, у которых состояние и комиссия меняются лишь событиями своего пула (и
//! самой сверкой: решение 560 — комиссия пары V2 по роутеру, check/quoter_fee.rs, пишется сверкой до итога стороны):
//! - не «каждым блоком» и не по времени (check/memory_proof_rules.rs own: per_block::needs, unevented, transfer_in,
//!   TWAMM Ekubo), не лёгкое чтение комиссии каждым блоком (per_block::touched — Slipstream / Aero dynamic fee,
//!   per_block::integral_light — Algebra Integral, Hydrex);
//! - V2 вида Base с dex.v2_fee_source = fixed (своя комиссия пары читается отдельно — не берём);
//! - Uniswap V3 / PancakeSwap V3 вида Base без fee() при каждом чтении (pools/fee_fresh.rs) и без swapFee фабрики
//!   (pools/fee_override.rs);
//! - Uniswap V4 / PancakeSwap Infinity CL вида Base без крючка и без динамической комиссии (0x800000).
//!
//! Остальные виды (Algebra, Solidly, Curve, DODO, Balancer, LB, Fusion …) — прежним путём.
//! Узел не отдал логи (предел диапазона, сбой) — пачка без доказанных пулов (прежний путь), а отказанный размах
//! запоминается (`Span`): дальше в запрос идут только пулы с меньшим размахом H − synced_block (размах — факт ответа
//! узла, сбрасывается в начале полного прохода). Голову не получили — None (пулы читают свою голову, как раньше).
//! Кто вызывает: check/quoter_cycle.rs (prepare), check/quoter_one.rs (Batch).
//! От чего зависит: node/rpc.rs, node/call.rs, check/quoter_block.rs (head_of), check/quoter_batch_rules.rs (чистые
//! правила: белый список, фильтры, доказанные пулы), pools/registry.rs.
//! Настройки: dex.v2_fee_source [DEX] (только чтение — для белого списка).
//!
//! eth_blockNumber, eth_getLogs(filter: address, topics, fromBlock, toBlock) — execution-apis
//! https://github.com/ethereum/execution-apis/tree/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth

use std::collections::HashMap;

use alloy::rpc::types::Log;
use serde_json::{Value, json};

use crate::core::types::PoolRef;

use super::super::node::{call, rpc};
use super::super::pools::listen::Pools;
use super::super::pools::registry::Entry;
pub use super::quoter_batch_rules::{Hit, filters, hits, memory_kind, proven_by};
use super::quoter_block::head_of;

/// Голова пачки и доказанные пулы: ссылка → позиция памяти (synced_block, synced_log) на момент доказательства.
#[derive(Debug, Clone, Default)]
pub struct Batch {
    pub head: u64,
    proven: HashMap<PoolRef, (u64, Option<u64>)>,
}

impl Batch {
    /// Доказан ли пул для этой записи памяти: позиция памяти не сменилась с доказательства (иначе память уже другая —
    /// например, перечитана на блоке после H). Ошибок нет.
    pub fn memory(&self, e: &Entry) -> bool {
        self.proven.get(&e.pool.reference) == Some(&(e.synced_block, e.synced_log))
    }

    /// Сколько пулов доказано. Ошибок нет.
    pub fn proven_len(&self) -> usize {
        self.proven.len()
    }
}

/// Отказанный узлом размах eth_getLogs (блоков) — пулы с размахом не меньше в запрос не идут.
#[derive(Debug, Clone, Copy, Default)]
pub struct Span {
    refused: Option<u64>,
}

impl Span {
    /// Пул с размахом `span` идёт в запрос. Ошибок нет.
    pub fn fits(&self, span: u64) -> bool {
        self.refused.is_none_or(|r| span < r)
    }

    /// Узел не отдал логи за размах `span`. Ошибок нет.
    pub fn refuse(&mut self, span: u64) {
        self.refused = Some(self.refused.map_or(span, |r| r.min(span)));
    }

    /// Начало полного прохода — размах снова не ограничен. Ошибок нет.
    pub fn reset(&mut self) {
        self.refused = None;
    }
}

/// Голова и доказательство пачки (см. шапку). Принимает: пулы, ссылки пачки, отказанный размах. Возвращает: Batch;
/// None — голову не получили. Ошибок нет.
pub async fn prepare(p: &Pools, refs: &[PoolRef], span: &mut Span) -> Option<Batch> {
    let raw = rpc::call_raw(&p.ctx, "eth_blockNumber", json!([]))
        .await
        .ok()?;
    let head = head_of(&raw).ok()?;
    let entries: Vec<_> = refs.iter().filter_map(|r| p.reg.entry(r)).collect();
    let list: Vec<&Entry> = entries
        .iter()
        .map(|e| &**e)
        .filter(|e| {
            e.valid && !e.asleep && e.synced_block <= head && span.fits(head - e.synced_block)
        })
        .filter(|e| memory_kind(&p.ctx, e))
        .collect();
    let mut batch = Batch {
        head,
        proven: HashMap::new(),
    };
    let Some(from) = list.iter().map(|e| e.synced_block).min() else {
        return Some(batch);
    };
    let mut logs: Vec<Hit> = Vec::new();
    for mut f in filters(&list) {
        f["fromBlock"] = Value::String(call::block_tag(from));
        f["toBlock"] = Value::String(call::block_tag(head));
        match rpc::call::<Vec<Log>>(&p.ctx, "eth_getLogs", json!([f])).await {
            Ok(l) => logs.extend(hits(&l)),
            Err(_) => {
                span.refuse(head - from);
                return Some(batch);
            }
        }
    }
    batch.proven = proven_by(&list, &logs);
    Some(batch)
}
