//! Файл: venues/bsc_dex/pools/universe_tail.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта) — хвост истории своего узла для видов пулов без
//! перечисления по состоянию (обобщение pools/history_v4.rs): события создания пулов фабрик подключённых DEX за блоки
//! [место чтения, голова] кусками dex.logs_block_batch, ОДНИМ eth_getLogs на кусок для всех фабрик вида (адрес —
//! массив, topics — событие создания), через очередь служб (окружение служб). Найденное — в SQLite (universe_store,
//! источник «хвост»), затем место чтения сдвигается (сбой между ними — кусок перечитается, запись та же).
//! Место чтения: сохранённое (uni_last) или, если его нет, — блок 0: по фактам узлов (node-facts-2026-12-17.md)
//! Ethereum отдаёт всю историю (полная история своим узлом), Base до блока 58 000 000 отдаёт пусто; поведение BSC
//! старше окна индекса (--history.logs=600000) не записано — ответ узла с ошибкой останавливает хвост с причиной в
//! журнале и на экране (не тихо), запись нужна с сервера (dev-2.md). Старые пулы BSC/Base старше окна — импорт
//! (universe_import.rs, по ответу Т5).
//! Сейчас вид — V3 и форки (PoolCreated фабрики dex.factory); Algebra, V4/Infinity (Initialize), Balancer V2 — тем же
//! путём со своей темой события (задача этапа, docs/TASKS.md).
//! Кто вызывает: pools/universe.rs (задача службы).
//! От чего зависит: ctx.rs, node/rpc.rs, node/call.rs (block_tag), pools/scan.rs (batch_size), pools/abi_v2v3.rs
//! (IV3Factory::PoolCreated), pools/families.rs, pools/universe_store.rs.
//! Настройки: dex.logs_block_batch [bsc_dex] (по сети: Ethereum ≤ 1 000 000, BSC ≤ 5 000, Base ≤ 100 000 — FIRST_RUN),
//! dex.factory [DEX].
//!
//! eth_getLogs(filter {address: массив, topics, fromBlock, toBlock}) —
//! https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/filter.yaml ;
//! PoolCreated — https://github.com/Uniswap/v3-core/blob/main/contracts/interfaces/IUniswapV3Factory.sol .

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, U64};
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::call::block_tag;
use super::super::node::rpc;
use super::abi_v2v3::IV3Factory;
use super::universe_store::{self as store, SRC_TAIL, UniPool};

/// Пулы V3 из логов PoolCreated (лог не от фабрики из списка или не по ABI — пропуск). Принимает: id DEX по адресу
/// фабрики, логи. Возвращает: пулы. Ошибок нет.
pub fn parse_v3(dex_of: &dyn Fn(Address) -> Option<String>, logs: &[Log]) -> Vec<UniPool> {
    logs.iter()
        .filter_map(|log| {
            // Только событие PoolCreated (тема 0) фабрики из списка.
            (log.topics().first() == Some(&IV3Factory::PoolCreated::SIGNATURE_HASH)).then_some(())?;
            let family = dex_of(log.inner.address)?;
            let e = IV3Factory::PoolCreated::decode_log_data(&log.inner.data).ok()?;
            Some(UniPool {
                family,
                address: e.pool,
                token0: e.token0,
                token1: e.token1,
                source: SRC_TAIL.into(),
                block: log.block_number.unwrap_or_default(),
                live: true,
                id: None,
            })
        })
        .collect()
}

/// Куски [from, to] по `batch` блоков. Ошибок нет (batch 0 — один кусок).
pub fn chunks(from: u64, to: u64, batch: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut s = from;
    while s <= to {
        let e = to.min(s.saturating_add(batch.max(1) - 1));
        out.push((s, e));
        s = e + 1;
    }
    out
}

/// Хвост V3 фабрик `factories` (id DEX, адрес) до головы: читает, сохраняет, сдвигает место (ключ «v3»).
/// Возвращает: найденные пулы. Ошибки: NotConfigured (dex.logs_block_batch), узел (текст с блоками), база.
pub async fn run_v3(ctx: &Ctx, factories: &[(String, Address)]) -> GatewayResult<Vec<UniPool>> {
    if factories.is_empty() {
        return Ok(Vec::new());
    }
    let batch = super::scan::batch_size(ctx)?;
    let head: U64 = rpc::call(ctx, "eth_blockNumber", json!([])).await?;
    let from = store::last(ctx, "v3", SRC_TAIL).await?.unwrap_or(0);
    let addrs: Vec<Address> = factories.iter().map(|f| f.1).collect();
    let dex_of = |a: Address| factories.iter().find(|f| f.1 == a).map(|f| f.0.clone());
    let mut found = Vec::new();
    for (s, e) in chunks(from, head.to::<u64>(), batch) {
        let filter = json!({
            "address": addrs,
            "topics": [[IV3Factory::PoolCreated::SIGNATURE_HASH]],
            "fromBlock": block_tag(s),
            "toBlock": block_tag(e),
        });
        let logs: Vec<Log> = rpc::call(ctx, "eth_getLogs", json!([filter])).await.map_err(|mut err| {
            err.message = format!("вселенная DEX ↔ DEX, хвост V3: блоки {s}–{e}: {}", err.message);
            err
        })?;
        let pools = parse_v3(&dex_of, &logs);
        store::save_pools(ctx, &pools).await?;
        store::set_last(ctx, "v3", SRC_TAIL, e + 1).await?;
        found.extend(pools);
    }
    Ok(found)
}
