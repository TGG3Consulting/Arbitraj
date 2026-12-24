//! Файл: tests/private_buy_common/mod.rs
//! Что делает: сцена тестов решения 627 (закрытая отправка покупок Ethereum): площадка DEX выбранной сети на настоящей
//! SQLite, кошелёк с ключом из примера EIP-155, локальный узел и локальные адреса каналов. Узел и каналы записывают тела
//! запросов как есть. Транзакция «попала», когда она пришла в открытый канал или закрытый канал BSC. Наружу ничего не уходит.
//! Кто вызывает: tests/{private_buy_guard_627, sequencer_endpoint_627}.rs. От чего зависит: axum, arb::venues::bsc_dex. Настройки: числа сцены.
#![allow(dead_code)]

use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::Duration;

use alloy_primitives::{B256, hex, keccak256};
use axum::extract::{Path, State};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::wallet::nonce::Nonces;

pub const HEAD: u64 = 24_000_000;
pub const NONCE: u64 = 7;
const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Сеть сцены: площадка, chainId, id сети, модель газа, монета газа.
#[derive(Clone, Copy)]
pub struct Net {
    pub place: &'static str,
    pub all: &'static [&'static str],
    pub chain_id: u64,
    pub chain: &'static str,
    pub gas_mode: &'static str,
    pub ticker: &'static str,
}

pub const BSC: Net = Net { place: "bsc_dex", all: &["bsc_dex"], chain_id: 56, chain: "bsc", gas_mode: "legacy", ticker: "BNB" };
pub const ETH: Net =
    Net { place: "eth_dex", all: &["eth_dex"], chain_id: 1, chain: "ethereum", gas_mode: "ethereum_eip1559", ticker: "ETH" };

/// Узел и каналы: тела отправок (канал, тело) по порядку и «транзакция в блоке».
pub struct Wire {
    net: Net,
    pub posts: Mutex<Vec<(String, Value)>>,
    pub landed: AtomicBool,
}

/// Подписанные байты из тела отправки: одиночная — строкой, бандл — первая транзакция.
pub fn raw_of(body: &Value) -> String {
    let p = &body["params"][0];
    p.as_str().or_else(|| p["txs"][0].as_str()).unwrap().to_string()
}

async fn channel(State(w): State<Arc<Wire>>, Path(id): Path<String>, Json(q): Json<Value>) -> Json<Value> {
    if q["method"] == "eth_chainId" {
        return Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": format!("{:#x}", w.net.chain_id)}));
    }
    let hash = keccak256(hex::decode(raw_of(&q)).unwrap());
    w.posts.lock().unwrap().push((id, q.clone()));
    w.landed.store(true, Ordering::SeqCst);
    Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": hash}))
}

async fn node(State(w): State<Arc<Wire>>, Json(q): Json<Value>) -> Json<Value> {
    let p = &q["params"];
    let landed = w.landed.load(Ordering::SeqCst);
    let now = chrono::Utc::now().timestamp();
    let result = match q["method"].as_str().unwrap() {
        "eth_chainId" => json!(format!("{:#x}", w.net.chain_id)),
        "eth_blockNumber" => json!(format!("{HEAD:#x}")),
        // 1 gwei; газ — успешная симуляция tests/data/executor_v5_bsc_live_2026-11-23 (178 150).
        "eth_gasPrice" => json!("0x3b9aca00"),
        "eth_estimateGas" => json!("0x2b7e6"),
        "eth_getBalance" => json!("0x56bc75e2d63100000"),
        "eth_getTransactionCount" => json!(format!("{:#x}", NONCE + u64::from(landed))),
        "eth_getBlockByNumber" => json!({"number": p[0], "hash": B256::repeat_byte(1), "timestamp": format!("{now:#x}"),
            "baseFeePerGas": "0x3b9aca00", "transactions": []}),
        "eth_getTransactionReceipt" if landed => json!({"transactionHash": p[0], "blockNumber": format!("{:#x}", HEAD + 1),
            "blockHash": B256::repeat_byte(1), "transactionIndex": "0x1", "status": "0x1", "gasUsed": "0x2b7e6",
            "effectiveGasPrice": "0x3b9aca00", "logs": []}),
        "eth_getTransactionReceipt" | "eth_getTransactionByHash" => Value::Null,
        m => return Json(json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": -32601, "message": format!("узел теста: {m}")}})),
    };
    Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": result}))
}

async fn nodes(state: State<Arc<Wire>>, Json(body): Json<Value>) -> Json<Value> {
    let Value::Array(all) = body else { return node(state, Json(body)).await };
    let mut out = Vec::new();
    for q in all {
        out.push(node(state.clone(), Json(q)).await.0);
    }
    Json(Value::Array(out))
}

/// Настройка сцены. Паника — не принята.
pub async fn set(c: &Ctx, name: &str, scope: Scope, v: Value) {
    c.settings.set(name, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

/// Включает канал `id` на локальный адрес сцены. `chain` — channel.chain (None — не задана, как у каналов BSC).
pub async fn channel_on(c: &Ctx, url: &str, id: &str, method: &str, chain: Option<&str>) {
    let s = || Scope::Channel(id.into());
    for (name, v) in [
        ("channel.enabled", json!(true)), ("channel.url", json!(format!("{url}/send/{id}"))), ("channel.method", json!(method)),
        ("channel.min_gas_price_gwei", json!("0.05")), ("channel.tip_enabled", json!(false)),
    ] {
        set(c, name, s(), v).await;
    }
    if let Some(chain) = chain {
        set(c, "channel.chain", s(), json!(chain)).await;
    }
}

/// Сцена сети `net`. Возвращает: записи отправок, адрес сервера, окружение и очередь кошелька.
pub async fn scene(net: Net, name: &str) -> (Arc<Wire>, String, Env, Nonces) {
    let wire = Arc::new(Wire { net, posts: Mutex::default(), landed: AtomicBool::new(false) });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/node", post(nodes)).route("/send/{id}", post(channel)).with_state(wire.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });

    let dir = std::env::temp_dir().join(format!("arb-private-buy-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let journal = Journal::new(db.clone(), broadcast::channel(64).0);
    let settings = Store::load(db, broadcast::channel(64).0, journal.clone()).await.unwrap();
    let c = Ctx {
        raw: RawLog::start(dir.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place { id: net.place, all: net.all },
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    };
    for name in ["http.timeout_ms", "http.body_idle_ms", "http.total_ms"] {
        set(&c, name, Scope::Global, json!(5000)).await;
    }
    set(&c, "http.max_body_bytes", Scope::Global, json!(1_000_000)).await;
    let mut rows = vec![
        ("dex.chain", json!(net.chain)), ("dex.evm_chain_id", json!(net.chain_id)), ("dex.gas_mode", json!(net.gas_mode)),
        ("dex.gas_ticker", json!(net.ticker)), ("bsc.node_http_url", json!(format!("{url}/node"))),
        ("bsc.node_http_rps", json!(100_000)), ("send.gas_price_markup_pct", json!("0")), ("send.gas_limit_margin_pct", json!("20")),
        ("send.max_wait_blocks", json!(5)), ("send.bundle_max_blocks", json!(2)), ("send.cancel_gas_bump_pct", json!("12.5")),
        ("send.cancel_max_gas_gwei", json!("5")), ("send.cancel_max_attempts", json!(3)), ("send.queue_max_wait_s", json!(30)),
        ("send.replaced_confirm_blocks", json!(3)), ("send.deposit_confirmations", json!(1)),
        ("feed.stale_after_ms", json!(600_000)), ("feed.max_block_age_ms", json!(600_000)),
    ];
    if net.gas_mode != "legacy" {
        rows.extend([("send.tip_mode", json!("fixed")), ("send.priority_fee_gwei", json!("0.1")), ("send.max_fee_margin_pct", json!("25"))]);
    }
    for (name, v) in rows {
        set(&c, name, Scope::Venue(net.place.into()), v).await;
    }
    let pw = || Zeroizing::new("local-fixture".to_string());
    c.vault.create(pw(), KDF).await.unwrap();
    c.vault.change(pw(), "wallet.w1.key", Some(Zeroizing::new("46".repeat(32))), KDF).await.unwrap();
    c.settings.accounts().add("w1", "w1", "wallet.w1.key", &format!("{}:w1", net.place), "тест").await.unwrap();

    let env = Env {
        ctx: c.with_account("w1"),
        heads: Default::default(), stats: Default::default(), gas: Default::default(),
        inflows: Default::default(), allow: Default::default(), wake: Default::default(),
    };
    // Голова стоит на HEAD, пока отправки не было, — предел блока бандла в записи один и тот же; потом растёт.
    let (heads, w) = (env.heads.clone(), wire.clone());
    tokio::spawn(async move {
        for number in HEAD.. {
            let millis = chrono::Utc::now().timestamp_millis() as u64;
            heads.remember_time(number, BlockTime { secs: millis / 1000, millis });
            heads.observe(number);
            while w.posts.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    while env.heads.latest().is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    (wire, url, env, Nonces::default())
}
