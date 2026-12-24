//! Файл: venues/bsc_dex/pools/lunar/tip.rs
//! Что делает: решение 628 (T628-01) — предел чаевых пула LunarBase из его состояния. Библиотека цены пула берёт
//! надбавку к комиссии, когда чаевые транзакции (tx.gasprice − block.basefee) выше порога; котировка бота идёт без цены
//! газа и надбавки не видит. Порог и крутизна — одно слово хранилища прокси: младшие 64 бита — порог, wei; старшие —
//! крутизна, 0 — надбавки нет.
//! Смысл слова проверен подменой хранилища в eth_simulateV1 (scripts/record_lunarbase_tip.py, запись
//! tests/data/lunarbase_2026-12-24/tips.json): одинаков у Base и BSC, у прежней и новой реализации. Место слова — часть
//! кода реализации; её хеш сверяет pools/pmm_attest.rs на том же блоке, а смену проверяет scripts/record_lunarbase_impl.py.
//! Кто вызывает: pools/lunar/market.rs (load, фоновое чтение пула). Кто судит по пределу — exec/tip_gate.rs.
//! От чего зависит: node/rpc.rs. Настройки: нет.
//!
//! eth_getStorageAt — https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/state.yaml .

use alloy_primitives::{Address, B256, b256};
use serde_json::{Value, json};

use crate::gateway::errors::GatewayResult;
use crate::venues::bsc_dex::{ctx::Ctx, node::rpc};

/// Слово «порог чаевых и крутизна надбавки» в хранилище пула.
pub const WORD: B256 = b256!("9832e62c6c6e13b4465b385de9f563995a2974f4f839176dcccf0b12e5c11203");

/// Предел чаевых по слову хранилища, wei за газ. None — надбавки нет. Ошибок нет.
pub fn limit(word: B256) -> Option<u64> {
    let (slope, tip) = word.split_at(24);
    if slope.iter().all(|b| *b == 0) {
        return None;
    }
    tip.try_into().ok().map(u64::from_be_bytes)
}

/// Предел чаевых пула на блоке. Принимает: окружение, тег блока, пул. Ошибки: узел.
pub(super) async fn read(ctx: &Ctx, tag: &Value, pool: Address) -> GatewayResult<Option<u64>> {
    let word: B256 = rpc::call(ctx, "eth_getStorageAt", json!([pool, WORD, tag])).await?;
    Ok(limit(word))
}
