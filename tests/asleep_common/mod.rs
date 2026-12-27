//! Файл: tests/asleep_common/mod.rs
//! Что делает: стенд тестов решения 694 — рынок bsc_dex, пулы записи tests/data/market_asleep_2026-12 и узел (net.rs), который
//! отвечает только записанным. Условное: пороги глубины и сроки заданы здесь.
//! Кто вызывает: tests/asleep_*_694.rs. От чего зависит: tests/route_common (подключает вызывающий), arb::venues::bsc_dex.
#![allow(dead_code)]

mod drive;
pub mod net;

use std::collections::HashMap;

use alloy_primitives::{Address, Bytes, U256, address};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use arb::core::types::{Asset, PoolRef, PoolState};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::load_dodo;
use arb::venues::bsc_dex::pools::registry::Entry;

use super::route_common::{base, ctx};
use net::Net;

pub const DIR: &str = "tests/data/market_asleep_2026-12";
pub const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");
/// Голова сети в начале теста (условная).
pub const HEAD: u64 = 1000;

/// Рынок и узел. Приёмник событий ядра жив, пока жив стенд.
pub struct Stand {
    pub parts: Parts,
    pub p: Pools,
    pub net: Net,
    _events: mpsc::Receiver<MarketEvent>,
}

/// Файл записи.
pub fn file(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{DIR}/{name}")).unwrap()).unwrap()
}

/// Ответы записи: «контракт:данные вызова» → ответ.
pub fn answers() -> HashMap<String, Option<String>> {
    serde_json::from_value(file("answers.json")["answers"].clone()).unwrap()
}

/// Стенд на записи: настоящий USDT, пулов в реестре нет.
pub async fn stand() -> Stand {
    let parts = Parts::new(ctx().await);
    parts.tokens.set(&[Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) }]);
    parts.tokens.remember_decimals(USDT, 18);
    let book = answers();
    for (k, v) in &book {
        if let (Some(coin), Some(v)) = (k.strip_suffix(":0x313ce567"), v) {
            parts.tokens.remember_decimals(coin.parse().unwrap(), v.parse::<U256>().unwrap().to());
        }
    }
    with(parts, book).await
}

/// Стенд из готовой площадки и ответов узла.
pub async fn with(parts: Parts, book: HashMap<String, Option<String>>) -> Stand {
    let net = Net::start(book).await;
    let global = [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 9_000_000)];
    for (n, v) in global {
        put(&parts, n, Scope::Global, Some(json!(v))).await;
    }
    for (n, v) in [
        ("bsc.node_ws_url", json!(net.ws)),
        ("bsc.node_http_url", json!(net.http)),
        ("bsc.node_http_rps", json!(100_000)),
        ("bsc.pool_events_source", json!("ws")),
        ("venue.ws_silence_ms", json!(600_000)),
        ("feed.stale_after_ms", json!(600_000)),
        ("feed.max_block_age_ms", json!(600_000)), // Узел теста — на этой машине: без порога возраста блока чтений нет.
        ("dex.multicall3", json!(net::MC)),
        ("dex.load_batch", json!(100)),
        ("dex.tick_words", json!(3)),
        ("dex.integral_tick_steps", json!(4)),
        ("dex.pool_load_retries", json!(5)),
    ] {
        put(&parts, n, venue(), Some(v)).await;
    }
    let (out, events) = mpsc::channel(4096);
    let p = parts.pools(out);
    let s = Stand { parts, p, net, _events: events };
    s.head(HEAD);
    s
}

pub fn venue() -> Scope {
    Scope::Venue("bsc_dex".into())
}

async fn put(p: &Parts, name: &str, at: Scope, v: Option<Value>) {
    p.ctx.settings.set(name, at, v, "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Запись реестра о пуле записи: спит, прочитан до начала круга.
pub fn sleeping(kind: &str, fee: Option<u32>, reference: PoolRef, coin: &str, state: PoolState) -> Entry {
    let mut e = base(kind, fee, Address::ZERO, coin.parse().unwrap(), USDT);
    e.pool.reference = reference;
    e.pool.state = state;
    (e.asleep, e.synced_block, e.pool.block) = (true, HEAD - 1, HEAD - 1);
    e
}

pub fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

/// Пул DODO DPP записи № `i` с тем состоянием, что ответил узел.
pub fn dpp(i: usize) -> Entry {
    let x = &file("pools.json")["dpp"][i];
    let (pool, book) = (text(&x["pool"]).parse().unwrap(), answers());
    let ans: Vec<Bytes> = load_dodo::calls(pool)
        .iter()
        .map(|(a, d)| book[&format!("{a:#x}:{d}")].as_ref().unwrap().parse().unwrap())
        .collect();
    sleeping("dodo_dpp", None, PoolRef::Contract(pool), text(&x["coin"]), load_dodo::parse(&ans).unwrap())
}

/// Пул Lista U/USDT записи, ещё не прочитанный: на узле он на паузе.
pub fn lista_pool() -> Entry {
    let x = file("pools.json")["lista"][0].clone();
    let unread = PoolState::V2 { reserve0: U256::ZERO, reserve1: U256::ZERO };
    sleeping("lista_stableswap", None, PoolRef::Contract(text(&x["pool"]).parse().unwrap()), text(&x["coin"]), unread)
}

/// Задача теста на потоках со стеком бота (src/runtime.rs WORKER_STACK): чтение блока в отладочной сборке глубже 2 МиБ.
pub fn on_bot_stack(f: impl Future<Output = ()> + Send + 'static) {
    let mut rt = tokio::runtime::Builder::new_multi_thread();
    let rt = rt.worker_threads(2).enable_all().thread_stack_size(4 * 1024 * 1024).build().unwrap();
    rt.block_on(async { tokio::spawn(Box::pin(f)).await.unwrap() });
}

/// DPP без остатков — прежнее состояние пула, которого в записи нет.
pub fn drained(mut e: Entry) -> Entry {
    let PoolState::Pmm(d) = &mut e.pool.state else { panic!("не DODO") };
    (d.b, d.q) = (U256::ZERO, U256::ZERO);
    e
}

pub fn found(e: &Entry) -> (Found, String) {
    let p = &e.pool;
    let f = Found {
        family: e.family,
        reference: p.reference.clone(),
        token0: p.token0,
        token1: p.token1,
        coin: e.coin,
        fee_pips: p.fee_pips,
        tick_spacing: p.tick_spacing,
        bin_step: None,
        key: None,
        hooks: None,
    };
    (f, e.ticker.clone())
}

impl Stand {
    /// Новая голова сети — у бота и у узла.
    pub fn head(&self, n: u64) {
        self.net.head(n);
        self.p.heads.observe(n);
        let millis = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
        self.p.heads.remember_time(n, BlockTime { secs: millis / 1000, millis });
    }

    pub async fn set(&self, name: &str, v: Value) {
        put(&self.parts, name, venue(), Some(v)).await;
    }

    pub async fn unset(&self, name: &str) {
        put(&self.parts, name, venue(), None).await;
    }

    /// Снятая пауза Lista: paused() = 0 вместо записанной единицы.
    pub fn unpause(&self, r: &PoolRef) {
        self.net.put(format!("{:#x}:0x5c975abb", r.address()), Some(format!("0x{:064x}", 0)));
    }

    pub fn entry(&self, r: &PoolRef) -> Entry {
        self.p.reg.get(r).unwrap()
    }
}
