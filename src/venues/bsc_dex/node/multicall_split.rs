//! Файл: venues/bsc_dex/node/multicall_split.rs
//! Что делает: пачка Multicall3.aggregate3, которая не влезает в предел газа eth_call узла, — делится пополам, пока
//! каждая часть не уложится (базовое поведение, без настройки). Живой бот 28.11.2026 (Base, свой reth): пул
//! PancakeSwap V3 ETH 0x72ab388e…2d38 не читался больше 7 минут — слова TickLens полосы dex.tick_read_band_pct одним
//! aggregate3 → «код -32003: out of gas: gas required exceeds: 50000000». Предел газа eth_call — у узла (reth
//! `--rpc.gascap`, по умолчанию 50 000 000; geth — `--rpc.gascap`), а не у пачки: число вызовов в части газ не
//! ограничивает (одно слово плотного пула дороже сотни пустых), поэтому делится по факту отказа узла, а не по числу.
//! - Отказ узла «out of gas» / «out of memory» у части из ≥ 2 вызовов — часть делится на две половины, половины одного
//!   уровня идут к узлу одновременно, на ТОМ ЖЕ блоке (вызовы aggregate3 — view и друг от друга не зависят: итог тот же,
//!   что у одной пачки). Ответы собираются по порядку вызовов. Аудит settle-node п. 15: пачка шла на тег («latest» и
//!   т. п., не номер) — перед делением номер блока фиксируется (eth_blockNumber), и все части читают этот блок.
//! - Один вызов, который сам не влезает в предел, — ошибка узла как есть (данных нет — пул недостоверен, как раньше).
//! - Любая другая ошибка любой части — ошибка целиком (половина данных — не факт), как у одной пачки.
//!
//! Кто вызывает: node/multicall.rs (aggregate_raw — все пути Multicall3: view_many, try_many, try_chunks, чтение пулов
//! по событию load_v3_once.rs, пачечное чтение load_batch*.rs, чтение заранее prefetch_read.rs, сверка с квотером на
//! голове check/quoter_block.rs).
//! От чего зависит: node/multicall.rs (aggregate_once), node/rpc.rs (eth_blockNumber — номер блока тега), gateway/errors.rs.
//! Настройки: нет.
//!
//! Тексты отказа узла: reth — RpcInvalidTransactionError::BasicOutOfGas «out of gas: gas required exceeds: {0}»,
//! MemoryOutOfGas, PrecompileOutOfGas, InvalidOperandOutOfGas «out of gas: …», MemoryLimitOutOfGas «out of memory: …»;
//! код — EthRpcErrorCode::TransactionRejected (−32003) —
//! https://github.com/paradigmxyz/reth/blob/main/crates/rpc/rpc-eth-types/src/error/mod.rs ;
//! geth — vm.ErrOutOfGas «out of gas» (core/vm/errors.go), eth_call отдаёт его текстом ошибки.

use std::ops::Range;

use alloy_primitives::{Address, Bytes};

use crate::gateway::errors::{GatewayError, GatewayResult};

use super::super::ctx::Ctx;

/// Ответ одного вызова пачки: байты или текст отката.
pub type Answer = Result<Bytes, String>;

/// Отказ узла — предел газа (или памяти) eth_call: текст ошибки узла содержит «out of gas» или «out of memory» (см.
/// шапку). Принимает: ошибку шлюза (сообщение — «источник, код N: текст узла», venues/bsc_dex/errors.rs from_rpc).
/// Возвращает: true — пачку стоит поделить. Ошибок нет.
pub fn out_of_gas(e: &GatewayError) -> bool {
    let m = e.message.to_ascii_lowercase();
    m.contains("out of gas") || m.contains("out of memory")
}

/// Половины диапазона вызовов: [a, середина) и [середина, b). Диапазон из одного вызова не делится — None.
/// Ошибок нет.
pub fn halves(r: &Range<usize>) -> Option<(Range<usize>, Range<usize>)> {
    if r.len() < 2 {
        return None;
    }
    let mid = r.start + r.len() / 2;
    Some((r.start..mid, mid..r.end))
}

/// Пачка с делением по отказу «out of gas» (см. шапку). Принимает: окружение, адрес Multicall3, вызовы, блок.
/// Возвращает: ответ каждого вызова по порядку. Ошибки: узел (в том числе «out of gas» одного вызова), BadResponse.
pub async fn aggregate(
    ctx: &Ctx,
    multicall: Address,
    calls: &[(Address, Bytes)],
    block: &str,
) -> GatewayResult<Vec<Answer>> {
    // Первая попытка — вся пачка, как раньше: деление стоит обращений к узлу только у тех, кто не влез.
    let first = super::multicall::aggregate_once(ctx, multicall, calls, block).await;
    let mut todo = match first {
        Ok(list) => return Ok(list),
        Err(e) => match halves(&(0..calls.len())) {
            Some((a, b)) if out_of_gas(&e) => vec![a, b],
            _ => return Err(e),
        },
    };
    // Аудит settle-node п. 15: тег — один и тот же номер блока для всех частей.
    let pinned;
    let block = if block.starts_with("0x") {
        block
    } else {
        let n: alloy_primitives::U64 =
            super::rpc::call(ctx, "eth_blockNumber", serde_json::json!([])).await?;
        pinned = format!("{:#x}", n.to::<u64>());
        pinned.as_str()
    };
    let mut out: Vec<Option<Answer>> = vec![None; calls.len()];
    while !todo.is_empty() {
        let level = std::mem::take(&mut todo);
        let asks = level
            .iter()
            .map(|r| super::multicall::aggregate_once(ctx, multicall, &calls[r.clone()], block));
        let got = futures_util::future::join_all(asks).await;
        for (r, g) in level.into_iter().zip(got) {
            match g {
                Ok(list) => {
                    for (i, v) in r.zip(list) {
                        out[i] = Some(v);
                    }
                }
                Err(e) => match halves(&r) {
                    Some((a, b)) if out_of_gas(&e) => todo.extend([a, b]),
                    _ => return Err(e),
                },
            }
        }
    }
    // Каждый индекс покрыт ровно одной частью (halves делит без пропусков); пусто быть не может — на всякий случай
    // ответ «нет» вместо паники.
    Ok(out
        .into_iter()
        .map(|v| v.unwrap_or_else(|| Err("aggregate3: часть пачки без ответа".to_string())))
        .collect())
}
