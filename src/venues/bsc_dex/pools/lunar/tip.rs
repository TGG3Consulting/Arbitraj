//! Файл: venues/bsc_dex/pools/lunar/tip.rs
//! Что делает: решение 628 (T628-01) — предел чаевых пула LunarBase из его состояния. Библиотека цены пула берёт
//! надбавку к комиссии, когда чаевые транзакции (tx.gasprice − block.basefee) выше порога; котировка бота идёт без цены
//! газа и надбавки не видит. Порог и крутизна — одно слово хранилища прокси: младшие 64 бита — порог, wei; старшие —
//! крутизна, 0 — надбавки нет.
//! Смысл слова проверен подменой хранилища в eth_simulateV1 (scripts/record_lunarbase_tip.py, запись
//! tests/data/lunarbase_2026-12-24/tips.json): одинаков у Base и BSC, у прежней и новой реализации. Место слова — часть
//! кода реализации; её хеш сверяет pools/pmm_attest.rs на том же блоке, а смену проверяет scripts/record_lunarbase_impl.py.
//! Перед ордером (order_read.rs Order) узел не спрашивается — правило владельца «0 новых запросов»: предел берётся из
//! записи реестра, её обновляет фоновое чтение каждого блока. Слово целиком 0 — не «надбавки нет», а чужая раскладка
//! хранилища: ошибка, пул закрыт.
//! Кто вызывает: pools/lunar/market.rs (load). Кто судит по пределу — exec/tip_gate.rs.
//! От чего зависит: node/rpc.rs, pools/{order_read, registry}.rs. Настройки: нет.
//!
//! eth_getStorageAt — https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/state.yaml .

use alloy_primitives::{Address, B256, b256};
use serde_json::{Value, json};

use crate::core::types::{PoolRef, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::venues::bsc_dex::pools::order_read::{self, Reading};
use crate::venues::bsc_dex::pools::registry::Registry;
use crate::venues::bsc_dex::{ctx::Ctx, node::rpc};

/// Слово «порог чаевых и крутизна надбавки» в хранилище пула.
pub const WORD: B256 = b256!("9832e62c6c6e13b4465b385de9f563995a2974f4f839176dcccf0b12e5c11203");

/// Предел чаевых по слову хранилища, wei за газ; Ok(None) — надбавки нет. Ошибки: текст — слово пустое.
pub fn limit(word: B256) -> Result<Option<u64>, &'static str> {
    if word.is_zero() {
        return Err("слово предела чаевых пустое — раскладка хранилища другая, реализацию сверить заново");
    }
    let (slope, tip) = word.split_at(24);
    if slope.iter().all(|b| *b == 0) {
        return Ok(None);
    }
    Ok(tip.try_into().ok().map(u64::from_be_bytes))
}

/// Предел чаевых пула. Принимает: окружение, реестр, тег блока, пул. Ошибки: узел; BadResponse — слово пустое; NoRoute —
/// чтение перед ордером, а фоном пул ещё не прочитан.
pub async fn read(ctx: &Ctx, reg: &Registry, tag: &Value, pool: Address) -> GatewayResult<Option<u64>> {
    if order_read::mode() == Reading::Order {
        return match reg.entry(&PoolRef::Contract(pool)).as_deref().map(|e| &e.pool.state) {
            Some(PoolState::OraclePmm(d)) => Ok(d.tip_limit),
            _ => Err(ctx.err(ErrorCode::NoRoute, "LunarBase: предел чаевых фоном ещё не прочитан")),
        };
    }
    let word: B256 = rpc::call(ctx, "eth_getStorageAt", json!([pool, WORD, tag])).await?;
    limit(word).map_err(|why| ctx.err(ErrorCode::BadResponse, format!("LunarBase {pool:#x}: {why}")))
}
