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
//! Этап 2б: все виды, у которых в событии создания токены индексированы (created_log.rs sources и candidate_opt — тот
//! же разбор, что у наблюдателя новых пулов рынка, без условия «встречный токен»): V2-форки (PairCreated), V3-форки
//! (PoolCreated), Algebra / Integral / DirFee (Pool), Solidly, Slipstream, Kyber, LB, Maverick и прочие; V4, Uniswap V4 и
//! Infinity CL/Bin (Initialize менеджера — history_ekubo::parse_opt, как history_v4.rs) — пул-синглтон (UniPool.id).
//! Одно место чтения на все источники (ключ «created»): один eth_getLogs на кусок блоков для всех источников (адреса —
//! массив, topic0 — массив). Balancer V2 — TokensRegistered хранилища, пулы двух токенов (universe_balancer.rs). Без
//! хвоста (специальные события): Balancer V1/V3 и многотокенные V2, Curve crypto, Bancor, Uniswap V1, Aqua, LLAMMA,
//! Yield Basis, Euler, Carbon, Stabull, Ring, Infinity Stable, виды Shape::Wide — их пулы вселенной: засев рынком
//! (docs/TASKS.md).
//! Кто вызывает: pools/universe_waves.rs (проход волн), pools/universe_watch.rs (sources, parse — новые пулы в реальном
//! времени).
//! От чего зависит: ctx.rs, node/rpc.rs, node/call.rs (block_tag), pools/scan.rs (batch_size), pools/abi_v2v3.rs
//! pools/families.rs, pools/universe_store.rs, pools/created_log.rs (sources, candidate_opt),
//! pools/created_wide.rs (shape), pools/history_ekubo.rs (parse_opt — Initialize V4/Infinity).
//! Настройки: dex.logs_block_batch [bsc_dex] (по сети: Ethereum ≤ 1 000 000, BSC ≤ 5 000, Base ≤ 100 000 — FIRST_RUN),
//! dex.factory, dex.pool_manager [DEX].
//!
//! eth_getLogs(filter {address: массив, topics, fromBlock, toBlock}) —
//! https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/filter.yaml ;
//! PoolCreated — https://github.com/Uniswap/v3-core/blob/main/contracts/interfaces/IUniswapV3Factory.sol ;
//! Initialize — https://github.com/Uniswap/v4-core/blob/main/src/interfaces/IPoolManager.sol .

use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256, U64};
use serde_json::json;
use tokio::sync::mpsc;

use crate::gateway::errors::GatewayResult;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::node::call::block_tag;
use super::super::node::rpc;
use super::families::{Family, Proto};
use super::family_variant::Variant;
use super::universe_store::{self as store, SRC_TAIL, UniPool};

/// Ключ места чтения хвоста всех источников.
pub const TAIL_KEY: &str = "created";

/// Источник событий создания вселенной.
#[derive(Clone)]
pub struct Source {
    pub address: Address,
    pub topic: B256,
    pub v4: bool,
    pub family: &'static Family,
}

/// Вид без хвоста вселенной (см. шапку: событие без пары токенов или особый разбор). Ошибок нет.
fn special(f: &Family) -> bool {
    let v = f.variant;
    v.aqua()
        || v.llamma()
        || v.euler()
        || f.proto.is_curve_crypto()
        || matches!(
            v,
            Variant::YieldBasis
                | Variant::BalancerV1
                | Variant::BancorLegacy
                | Variant::BancorV3
                | Variant::UniswapV1
                | Variant::Stabull
                | Variant::Carbon
                | Variant::RingFew
        )
        || matches!(f.proto, Proto::BalancerV3 | Proto::InfinityStable)
        || super::created_wide::shape(f) == super::created_wide::Shape::Wide
}

/// Источники событий создания подключённых DEX для вселенной (см. шапку). Ошибок нет.
pub fn sources(ctx: &Ctx) -> Vec<Source> {
    super::created_log::sources(ctx)
        .into_iter()
        .filter(|(_, _, _, f)| !special(f))
        .map(|(address, topic, v4, family)| Source { address, topic, v4, family })
        .chain(super::universe_balancer::sources(ctx))
        .collect()
}

/// Пулы вселенной из логов создания (любая пара): лог не от источника или не по ABI — пропуск. Ошибок нет.
pub fn parse(ctx: &Ctx, srcs: &[Source], logs: &[Log]) -> Vec<UniPool> {
    logs.iter()
        .filter_map(|log| {
            let t0 = *log.topics().first()?;
            let s = srcs.iter().find(|s| s.address == log.inner.address && s.topic == t0)?;
            let block = log.block_number.unwrap_or_default();
            let f = s.family;
            if f.proto == Proto::BalancerV2 {
                return super::universe_balancer::parse(f, log);
            }
            if s.v4 {
                let x = super::history_ekubo::parse_opt(ctx, f, log).ok()??;
                let PoolRef::Singleton { manager, id } = x.reference else {
                    return None;
                };
                return Some(pool(f, manager, Some(id), (x.token0, x.token1), block));
            }
            // Встречного токена нет: пробуем каждый индексированный адрес как «встречный» — разбор candidate_opt
            // (тот же, что у рынка) отдаёт пару и пул.
            let c = log.topics().iter().skip(1).find_map(|t| {
                let q = Address::from_word(*t);
                super::created_log::candidate_opt(f, log, q).ok().flatten()
            })?;
            let addr: Address = c.pool.parse().ok()?;
            let (a, b) = super::discover::sorted(c.coin, c.quote);
            Some(pool(f, addr, None, (a, b), block))
        })
        .collect()
}

/// Пул вселенной источника «хвост». Ошибок нет.
fn pool(f: &Family, address: Address, id: Option<B256>, (t0, t1): (Address, Address), block: u64) -> UniPool {
    UniPool {
        family: f.id.to_string(),
        address,
        token0: t0,
        token1: t1,
        source: SRC_TAIL.into(),
        block,
        live: true,
        id,
    }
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

/// Хвост всех источников `srcs` до головы кусками dex.logs_block_batch: читает, сохраняет, сдвигает место (ключ
/// TAIL_KEY); каждый кусок с находками — в канал `found` (предотбор и подключение — universe_live.rs). Возвращает: число
/// найденных пулов.
/// Ошибки: NotConfigured (dex.logs_block_batch), узел (текст с блоками), база.
pub async fn run(ctx: &Ctx, srcs: &[Source], found: &mpsc::Sender<Vec<UniPool>>) -> GatewayResult<usize> {
    if srcs.is_empty() {
        return Ok(0);
    }
    let batch = super::scan::batch_size(ctx)?;
    let head: U64 = rpc::call(ctx, "eth_blockNumber", json!([])).await?;
    let from = store::last(ctx, TAIL_KEY, SRC_TAIL).await?.unwrap_or(0);
    let mut addrs: Vec<Address> = srcs.iter().map(|s| s.address).collect();
    addrs.sort();
    addrs.dedup();
    let mut topics: Vec<B256> = srcs.iter().map(|s| s.topic).collect();
    topics.sort();
    topics.dedup();
    let mut n = 0;
    for (s, e) in chunks(from, head.to::<u64>(), batch) {
        let filter = json!({
            "address": addrs,
            "topics": [topics],
            "fromBlock": block_tag(s),
            "toBlock": block_tag(e),
        });
        let logs: Vec<Log> = rpc::call(ctx, "eth_getLogs", json!([filter])).await.map_err(|mut err| {
            err.message = format!("вселенная DEX ↔ DEX, хвост событий создания: блоки {s}–{e}: {}", err.message);
            err
        })?;
        let pools = parse(ctx, srcs, &logs);
        store::save_pools(ctx, &pools).await?;
        store::set_last(ctx, TAIL_KEY, SRC_TAIL, e + 1).await?;
        n += pools.len();
        if !pools.is_empty() {
            // Приём закрыт (служба останавливается) — найденное уже в SQLite.
            let _ = found.send(pools).await;
        }
    }
    Ok(n)
}
