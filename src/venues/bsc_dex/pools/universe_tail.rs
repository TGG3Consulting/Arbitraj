//! Файл: venues/bsc_dex/pools/universe_tail.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта) — хвост истории своего узла для видов пулов без
//! перечисления по состоянию (обобщение pools/history_v4.rs): события создания пулов фабрик подключённых DEX за блоки
//! [место чтения, голова] кусками dex.logs_block_batch, ОДНИМ eth_getLogs на кусок для всех фабрик вида (адрес —
//! массив, topics — событие создания), через очередь служб (окружение служб). Найденное — в SQLite (universe_store,
//! источник «хвост»), затем место чтения сдвигается (сбой между ними — кусок перечитается, запись та же).
//! Место чтения: сохранённое (uni_last) или блок 0 (node-facts-2026-12-17.md: Ethereum отдаёт всю историю, Base до
//! блока 58 000 000 — пусто; BSC старше окна индекса — не записано: ошибка узла останавливает хвост с причиной в журнале
//! и на экране, запись нужна с сервера — dev-2.md). Старые пулы BSC/Base — перечисление по состоянию и импорт (Т5).
//! Этап 2б: источники и разбор — created_log.rs (sources, candidate_opt — как у рынка, без условия «встречный токен»);
//! V4/Infinity/Ekubo — Initialize менеджера (history_ekubo::parse_opt), пул-синглтон (UniPool.id). Одно место чтения
//! (ключ «created»), один eth_getLogs на кусок для всех источников. Balancer V2 — universe_balancer.rs (все пары).
//! Этап 2в: события с токенами в данных (Shape::Wide — Maverick, LB, Basin, DODO, Metric и др.) — тот же разбор рынка
//! candidate_opt, встречным пробуется каждый адрес события (индексированные поля и слова данных, universe_special::
//! words); особые виды (Balancer V1/V3, Curve crypto, Bancor, Uniswap V1, EulerSwap, Carbon, Stabull, LLAMMA, Yield
//! Basis) — universe_special.rs (функции рынка, все пары пула); Infinity Stable (пул в крючке) — ключ PoolId как у рынка
//! (UniPool.cand). Этап 2г: Ring (пары обёрток → исходные монеты) и NewStableSwapPair PancakeSwap/Lista —
//! universe_extra.rs; без хвоста — только Aqua (её программы читает волна universe_aqua.rs).
//! Кто вызывает: pools/universe_waves.rs (проход волн), pools/universe_watch.rs (sources, resolve — новые пулы).
//! От чего зависит: ctx.rs, node/{rpc, call}.rs, pools/{scan, families, universe_store, created_log, universe_special,
//! universe_balancer, history_ekubo}.rs.
//! Настройки: dex.logs_block_batch [bsc_dex] (по сети: Ethereum ≤ 1 000 000, BSC ≤ 5 000, Base ≤ 100 000 — FIRST_RUN),
//! dex.factory, dex.pool_manager [DEX].
//!
//! eth_getLogs — https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/filter.yaml ;
//! PoolCreated — IUniswapV3Factory.sol (v3-core); Initialize — IPoolManager.sol (v4-core).

use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256, U64};
use serde_json::json;
use tokio::sync::mpsc;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::call::block_tag;
use super::super::node::rpc;
use super::families::{Family, Proto};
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

/// Вид без хвоста вселенной (см. шапку). Ошибок нет.
fn special(f: &Family) -> bool {
    f.variant.aqua()
}

/// Источники событий создания подключённых DEX для вселенной (см. шапку). Ошибок нет.
pub fn sources(ctx: &Ctx) -> Vec<Source> {
    super::created_log::sources(ctx)
        .into_iter()
        .filter(|(_, _, _, f)| !special(f))
        .map(|(address, topic, v4, family)| Source { address, topic, v4, family })
        .chain(super::universe_balancer::sources(ctx)).chain(super::universe_extra::sources(ctx)).chain(super::universe_books::sources(ctx))
        .collect()
}

/// Пулы вселенной из логов создания (любая пара) видов с разбором без узла; особые виды (universe_special::handles) —
/// пропуск (их разбирает resolve). Лог не от источника или не по ABI — пропуск. Ошибок нет.
pub fn parse(ctx: &Ctx, srcs: &[Source], logs: &[Log]) -> Vec<UniPool> {
    logs.iter()
        .flat_map(|log| {
            let t0 = log.topics().first().copied().unwrap_or_default();
            let s = srcs.iter().find(|s| s.address == log.inner.address && s.topic == t0);
            s.filter(|s| !super::universe_special::handles(s.family)).map_or_else(Vec::new, |s| one(ctx, s, log))
        })
        .collect()
}

/// Все пулы логов: parse и особые виды (universe_special.rs resolve — функции рынка, чтение с узла окружением
/// вызывающего). Принимает: окружение, хабы (якорь вселенной и обёртка натива), источники, логи. Ошибок нет.
pub async fn resolve(ctx: &Ctx, hubs: &[Address], srcs: &[Source], logs: &[Log]) -> Vec<UniPool> {
    let mut out = parse(ctx, srcs, logs);
    for log in logs {
        let t0 = log.topics().first().copied().unwrap_or_default();
        let found = srcs.iter().find(|s| s.address == log.inner.address && s.topic == t0);
        if let Some(s) = found.filter(|s| super::universe_special::handles(s.family)) {
            out.extend(super::universe_special::resolve(ctx, hubs, s.family, log).await);
        }
    }
    out
}

/// Пулы одного лога вида с разбором без узла. Ошибок нет (не по ABI — пусто).
fn one(ctx: &Ctx, s: &Source, log: &Log) -> Vec<UniPool> {
    let block = log.block_number.unwrap_or_default();
    let f = s.family;
    if f.variant.book_levels() {
        return super::universe_books::parse(f, log, block); // 585 ч. 4
    }
    if f.proto == Proto::BalancerV2 {
        return super::universe_balancer::parse(f, log);
    }
    if s.v4 {
        let Some(x) = super::history_ekubo::parse_opt(ctx, f, log).ok().flatten() else {
            return Vec::new();
        };
        return match (&x.reference, &x.key) {
            (PoolRef::Singleton { manager, id }, _) => vec![pool(f, *manager, Some(*id), (x.token0, x.token1), block)],
            // Infinity Stable: ссылка — адрес крючка, проверка — по PoolId ключа (как created_log.rs one).
            (r, Some(k)) => {
                let mut p = pool(f, r.address(), None, (x.token0, x.token1), block);
                p.cand = Some(format!("{}", k.id()));
                vec![p]
            }
            _ => Vec::new(),
        };
    }
    // Встречного токена нет: каждый адрес события (индексированные поля и слова данных) пробуется встречным — разбор
    // candidate_opt (тот же, что у рынка) отдаёт пару и пул.
    let Some(c) = super::universe_special::words(log)
        .into_iter()
        .find_map(|q| super::created_log::candidate_opt(f, log, q).ok().flatten())
    else {
        return Vec::new();
    };
    let Ok(addr) = c.pool.parse::<Address>() else {
        return Vec::new();
    };
    let (a, b) = super::discover::sorted(c.coin, c.quote);
    vec![pool(f, addr, None, (a, b), block)]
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
        multi: false,
        cand: None,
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
/// TAIL_KEY); каждый кусок с находками (этап 2в: и особые виды — resolve, хабы — для видов со справочником пар) — в канал `found` (предотбор и подключение — universe_live.rs). Возвращает: число
/// найденных пулов.
/// Ошибки: NotConfigured (dex.logs_block_batch), узел (текст с блоками), база.
pub async fn run(ctx: &Ctx, hubs: &[Address], srcs: &[Source], found: &mpsc::Sender<Vec<UniPool>>) -> GatewayResult<usize> {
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
        let pools = resolve(ctx, hubs, srcs, &logs).await;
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
