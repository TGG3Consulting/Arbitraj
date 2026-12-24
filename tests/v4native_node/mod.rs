//! Файл: tests/v4native_node/mod.rs
//! Что делает: решение 584 (Д4) — локальный узел тестов нативного пути: отвечает eth_getCode, eth_getStorageAt и EXTCODEHASH (HASHER) тем,
//! что положено по адресу (коды из сети — tests/data/v4native_codes_2026-12-23, артефакты contracts/out/v7, слоты
//! конструктора), и помнит каждый запрос — тест считает запросы перед ордером. Логика бота не подменяется. Здесь же —
//! окружение нативного пула с настройками записи ЗИ3 (native, setup, switch_on) и сборка команд сделки (build).
//! Кто вызывает: tests/v4native_584_{open, warm, wake}.rs, tests/v4native_617_hooks.rs, tests/balancer_617_vault.rs.
//! От чего зависит: tokio, serde_json, route_common (вызывающий).
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::aliases::I24;
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::facts_disk;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::chain::Step;
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::exec::{chain_native, ur};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native_gate::SWITCH;

use super::route_common;

/// Привязка записи ЗИ3 (BSC, Universal Router Uniswap 2.0).
pub const ROUTER: &str = "0x1906c1d672b88cd1b9ac7593301ca990f94eae07";
pub const PERMIT2: &str = "0x000000000022D473030F116dDEE9F6B43aC78BA3";
pub const WBNB: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";

#[derive(Default)]
struct State {
    code: HashMap<Address, Bytes>,
    slot: HashMap<(Address, U256), B256>,
    down: bool,
    chain: Option<u64>,
    seen: Vec<String>,
}

/// Узел: адрес и состояние. Клон — тот же узел.
#[derive(Clone)]
pub struct Node {
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl Node {
    pub async fn start() -> Node {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let node = Node { url: format!("http://{}", l.local_addr().unwrap()), state: Arc::default() };
        let me = node.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let me = me.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let k = s.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..k]).to_string();
                    let v: Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null);
                    let body = match &v {
                        Value::Array(list) => Value::Array(list.iter().map(|v| me.answer(v)).collect()).to_string(),
                        v => me.answer(v).to_string(),
                    };
                    let n = body.len();
                    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {n}\r\nconnection: close\r\n\r\n");
                    let _ = s.write_all((head + &body).as_bytes()).await;
                });
            }
        });
        node
    }

    fn answer(&self, v: &Value) -> Value {
        let mut st = self.state.lock().unwrap();
        let at: Address = v["params"][0].as_str().unwrap_or_default().parse().unwrap_or_default();
        st.seen.push(format!("{} {at:#x}", v["method"].as_str().unwrap_or("?")));
        if st.down {
            return json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32000, "message": "node is down"}});
        }
        let out = match v["method"].as_str() {
            Some("eth_chainId") => json!(format!("{:#x}", st.chain.unwrap_or(56))),
            Some("eth_getCode") => json!(st.code.get(&at).cloned().unwrap_or_default()),
            Some("eth_getStorageAt") => {
                let slot: B256 = serde_json::from_value(v["params"][1].clone()).unwrap();
                json!(st.slot.get(&(at, slot.into())).copied().unwrap_or_default())
            }
            // EXTCODEHASH адресов кодом-подменой бота (check/facts_disk.rs HASHER) — как посчитал бы узел по своим кодам.
            Some("eth_call") if v["params"][2].to_string().contains(facts_disk::HASHER) => {
                let input: Bytes = serde_json::from_value(v["params"][0]["input"].clone()).unwrap();
                let hash = |w: &[u8]| st.code.get(&Address::from_slice(&w[12..])).map(keccak256).unwrap_or_default();
                json!(Bytes::from(input.chunks(32).flat_map(|w| hash(w).0).collect::<Vec<u8>>()))
            }
            _ => return json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32601, "message": "method not found"}}),
        };
        json!({"jsonrpc": "2.0", "id": v["id"], "result": out})
    }

    pub fn code(&self, at: Address, code: Bytes) {
        self.state.lock().unwrap().code.insert(at, code);
    }

    pub fn slot(&self, at: Address, slot: u8, word: Address) {
        self.state.lock().unwrap().slot.insert((at, U256::from(slot)), word.into_word());
    }

    /// Слово слота по его 32-байтному номеру (EIP-1967).
    pub fn word(&self, at: Address, slot: B256, word: B256) {
        self.state.lock().unwrap().slot.insert((at, slot.into()), word);
    }

    pub fn down(&self, down: bool) {
        self.state.lock().unwrap().down = down;
    }

    /// chainId ответа eth_chainId (не задан — 56).
    pub fn chain(&self, id: u64) {
        self.state.lock().unwrap().chain = Some(id);
    }

    /// Запросы с прошлого вызова (и забывает их).
    pub fn taken(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().seen)
    }

    /// Настройки узла и HTTP окружения — на этот узел.
    pub async fn attach(&self, ctx: &Ctx) {
        for (k, x) in [
            ("bsc.node_http_url", json!(self.url)),
            ("bsc.node_http_rps", json!(100)),
            ("http.timeout_ms", json!(5000)),
            ("http.body_idle_ms", json!(5000)),
            ("http.total_ms", json!(10000)),
            ("http.max_body_bytes", json!(1_000_000)),
        ] {
            ctx.settings.set(k, Scope::Global, Some(x), "тест").await.unwrap();
        }
    }
}

/// Код из сети BSC (tests/data/v4native_codes_2026-12-23/bsc).
pub fn net_code(name: &str) -> Bytes {
    std::fs::read_to_string(format!("tests/data/v4native_codes_2026-12-23/bsc/{name}.runtime.hex")).unwrap().trim().parse().unwrap()
}

pub async fn set(p: &Parts, k: &str, sc: Scope, x: Value) {
    p.ctx.settings.set(k, sc, Some(x), "тест").await.unwrap();
}

/// Нативный пул Uniswap V4 DEX `id` (ключ (0x0, USDT), обёртка площадки).
pub fn native(p: &Parts, id: &'static str) -> Entry {
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::ZERO,
        currency1: route_common::USDT,
        fee: 500,
        tick_spacing: I24::try_from(10i32).unwrap(),
        hooks: Address::ZERO,
    });
    let mut e = p.quoting().reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    e.family = families::make(id, "uniswap_v4").unwrap();
    e.pool.reference = PoolRef::Singleton { manager: Address::repeat_byte(0x4e), id: key.id() };
    (e.pool.token0, e.pool.token1) = (WBNB.parse().unwrap(), route_common::USDT);
    e.key = Some(key);
    e
}

/// DEX `id` вида `kind` с настройками записи, включатель «да».
pub async fn switch_on(p: &Parts, id: &str, kind: &str, permit2: &str) {
    for (k, x) in [("dex.kind", json!(kind)), ("dex.universal_router", json!(ROUTER)), ("dex.permit2", json!(permit2)), (SWITCH, json!(true))] {
        set(p, k, Scope::Dex(id.into()), x).await;
    }
}

/// Окружение: узел с кодом роутера, DEX `id` (switch_on), её нативный пул.
pub async fn setup(id: &'static str, kind: &str, permit2: &str) -> (Parts, Entry, Node) {
    let p = route_common::parts().await;
    let n = Node::start().await;
    n.code(ROUTER.parse().unwrap(), net_code("ur_uniswap"));
    n.attach(&p.ctx).await;
    set(&p, "dex.native_wrapped", Scope::Venue("bsc_dex".into()), json!(WBNB)).await;
    switch_on(&p, id, kind, permit2).await;
    let e = native(&p, id);
    (p, e, n)
}

/// Сборка команд сделки — построены ли; узла не касается.
pub async fn build(p: &Parts, e: &Entry) -> bool {
    let q = p.quoting();
    let order = Order { token_in: e.pool.token0, token_out: e.pool.token1, amount_in: U256::from(10u64), min_out: U256::from(1u8) };
    let s = Step { entry: e.clone(), order, from_wallet: true, to_wallet: true };
    let t = (ROUTER.parse().unwrap(), PERMIT2.parse().unwrap());
    chain_native::commands(&q.ctx, &s, ur::Format::Uniswap20, Address::repeat_byte(0xa1), t).await.is_ok()
}
