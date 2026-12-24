//! Файл: tests/module_send/mod.rs
//! Что делает: сцена тестов размещения модуля: площадка Arbitrum на настоящей SQLite, два кошелька со своими очередями, канал
//! секвенсора и локальный узел. Код модуля, данные и газ создания — запись симуляции публичного узла
//! (tests/data/module_deploy_2026-12-23, clober-v1); номер блока, nonce и квитанцию узел составляет сам: модули в сети ещё не
//! размещались. Ключи тестовые, в сеть ничего не уходит.
//! Кто вызывает: tests/{module_deploy_610_send, executor_deploy_610}.rs. От чего зависит: axum, arb::venues::bsc_dex. Настройки: числа сцены.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy::consensus::TxEnvelope;
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::{B256, hex};
use axum::{Json, Router, extract::State, routing::post};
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

const OLD: &str = "0x1111111111111111111111111111111111111111111111111111111111111111";
const HEAD: u64 = 536_119_482;
const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Узел теста: отправленные транзакции, «попала в блок», «квитанцию не отдаёт», «код после блока не отдаёт».
pub struct Net {
    pub row: Value,
    pub sent: Mutex<Vec<B256>>,
    pub landed: AtomicBool,
    broken: bool,
    pub mute: AtomicBool,
}

async fn rpc(State(n): State<Arc<Net>>, Json(q): Json<Value>) -> Json<Value> {
    let p = &q["params"];
    let landed = n.landed.load(Ordering::SeqCst);
    let now = chrono::Utc::now().timestamp();
    let result = match q["method"].as_str().unwrap() {
        "eth_chainId" => json!("0xa4b1"),
        "eth_blockNumber" => json!(format!("{HEAD:#x}")),
        "eth_estimateGas" => json!(format!("{:#x}", n.row["gas_used"].as_u64().unwrap())),
        "eth_getBalance" => json!("0xde0b6b3a7640000"),
        "eth_getTransactionCount" => json!(if landed { "0x1" } else { "0x0" }),
        "eth_getBlockByNumber" => json!({"number": p[0], "hash": B256::ZERO, "timestamp": format!("{now:#x}"), "baseFeePerGas": "0x1312d00", "transactions": []}),
        // ArbGasInfo.getMinimumGasPrice — 0,02 Gwei.
        "eth_call" => json!(format!("0x{:064x}", 20_000_000)),
        "eth_getCode" if landed && n.mute.load(Ordering::SeqCst) => return Json(json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": -32000, "message": "нет ответа"}})),
        "eth_getCode" if landed => n.row["code"].clone(),
        "eth_getCode" => json!("0x"),
        "eth_sendRawTransaction" => {
            let raw = hex::decode(p[0].as_str().unwrap()).unwrap();
            let tx = TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap();
            n.sent.lock().unwrap().push(*tx.tx_hash());
            json!(tx.tx_hash())
        }
        "eth_getTransactionReceipt" if n.broken => return Json(json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": -32000, "message": "нет ответа"}})),
        "eth_getTransactionReceipt" if landed => json!({
            "transactionHash": p[0], "blockNumber": format!("{HEAD:#x}"), "blockHash": B256::repeat_byte(1), "transactionIndex": "0x1",
            "status": "0x1", "gasUsed": format!("{:#x}", n.row["gas_used"].as_u64().unwrap()), "effectiveGasPrice": "0x1312d00", "logs": []
        }),
        "eth_getTransactionReceipt" | "eth_getTransactionByHash" => Value::Null,
        m => return Json(json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": -32601, "message": format!("узел теста: {m}")}})),
    };
    Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": result}))
}

/// Пачка или одиночный запрос.
async fn serve(state: State<Arc<Net>>, Json(body): Json<Value>) -> Json<Value> {
    let Value::Array(all) = body else { return rpc(state, Json(body)).await };
    let mut out = Vec::new();
    for q in all {
        out.push(rpc(state.clone(), Json(q)).await.0);
    }
    Json(Value::Array(out))
}

/// Настройка сцены. Паника — не принята.
pub async fn set(c: &Ctx, name: &str, scope: Scope, v: Value) {
    c.settings.set(name, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

/// Окружение площадки arb_dex на настоящей SQLite в своей папке `name`. Паника — сбой хранилища.
pub async fn blank(name: &str) -> Ctx {
    let dir = std::env::temp_dir().join(format!("arb-module-send-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let journal = Journal::new(db.clone(), broadcast::channel(64).0);
    let settings = Store::load(db, broadcast::channel(64).0, journal.clone()).await.unwrap();
    Ctx {
        raw: RawLog::start(dir.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place { id: "arb_dex", all: &["arb_dex"] },
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    }
}

/// Площадка Arbitrum с двумя кошельками и DEX `id` (настройки строки clober-v1; id у каждой сцены свой — отметка
/// размещения одна на процесс); `wait` — send.queue_max_wait_s. Возвращает: узел и окружения
/// кошельков со своими очередями.
pub async fn scene(id: &str, broken: bool, wait: u64) -> (Arc<Net>, [(Env, Nonces); 2]) {
    let all: Vec<Value> = serde_json::from_str(include_str!("../data/module_deploy_2026-12-23/deploy.json")).unwrap();
    let row = all.into_iter().find(|r| r["id"] == "clober-v1").unwrap();
    let net = Arc::new(Net { row, sent: Mutex::default(), landed: AtomicBool::new(false), broken, mute: AtomicBool::new(false) });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(serve)).with_state(net.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });

    let c = blank(id).await;
    let venue = || Scope::Venue("arb_dex".into());
    for (name, scope, v) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10_000)),
        ("http.max_body_bytes", Scope::Global, json!(10_000_000)),
        ("dex.chain", venue(), json!("arbitrum")),
        ("dex.evm_chain_id", venue(), json!(42161)),
        ("dex.gas_mode", venue(), json!("eip1559_l1")),
        ("dex.gas_ticker", venue(), json!("ETH")),
        ("dex.arb_gas_info", venue(), json!("0x000000000000000000000000000000000000006C")),
        ("bsc.node_http_url", venue(), json!(url)),
        ("bsc.node_http_rps", venue(), json!(100_000)),
        ("send.tip_mode", venue(), json!("fixed")),
        ("send.priority_fee_gwei", venue(), json!("0")),
        ("send.max_fee_margin_pct", venue(), json!("25")),
        ("send.gas_limit_margin_pct", venue(), json!("20")),
        ("send.queue_max_wait_s", venue(), json!(wait)),
        ("send.drop_wait_ms", venue(), json!(wait * 1000 - 500)),
        ("feed.max_block_age_ms", venue(), json!(wait * 1000 - 2000)),
        ("feed.stale_after_ms", venue(), json!(600_000)),
        ("send.replaced_confirm_blocks", venue(), json!(20)),
        ("send.deposit_confirmations", venue(), json!(1)),
    ] {
        set(&c, name, scope, v).await;
    }
    for (name, v) in [("enabled", json!(true)), ("url", json!(url)), ("method", json!("single")), ("chain", json!("arbitrum")), ("http_timeout_ms", json!(5000))] {
        set(&c, &format!("channel.{name}"), Scope::Channel("sequencer".into()), v).await;
    }
    let rows: Vec<Value> = serde_json::from_str(include_str!("../../config/first_run_dex.json")).unwrap();
    let dex = rows.iter().find(|r| r["id"] == "clober-v1" && r["network"] == "arbitrum").unwrap();
    for name in ["dex.kind", "dex.factory"] {
        set(&c, name, Scope::Dex(id.into()), dex["settings"][name].clone()).await;
    }
    set(&c, "dex.module_runtime_hashes", Scope::Dex(id.into()), json!([OLD])).await;

    let pw = || Zeroizing::new("local-fixture".to_string());
    c.vault.create(pw(), KDF).await.unwrap();
    for (wallet, byte) in [("w1", "46"), ("w2", "47")] {
        let secret = format!("wallet.{wallet}.key");
        c.vault.change(pw(), &secret, Some(Zeroizing::new(byte.repeat(32))), KDF).await.unwrap();
        c.settings.accounts().add(wallet, wallet, &secret, &format!("arb_dex:{wallet}"), "тест").await.unwrap();
    }
    let env = Env {
        ctx: c.clone(),
        heads: Default::default(),
        stats: Default::default(),
        gas: Default::default(),
        inflows: Default::default(),
        allow: Default::default(),
        wake: Default::default(),
    };
    let heads = env.heads.clone();
    let beat = move |number: u64| {
        let millis = chrono::Utc::now().timestamp_millis() as u64;
        heads.remember_time(number, BlockTime { secs: millis / 1000, millis });
        heads.observe(number);
    };
    beat(HEAD);
    tokio::spawn(async move {
        for number in HEAD + 1.. {
            tokio::time::sleep(Duration::from_millis(50)).await;
            beat(number);
        }
    });
    // Прогрев цены газа — как фон бота: без него минимум канала секвенсора не прочитан.
    env.gas.fees(&c, &env.heads).await.unwrap_or_else(|e| panic!("цена газа: {}", e.message));
    let of = |wallet: &str| (Env { ctx: c.with_account(wallet), ..env.clone() }, Nonces::default());
    (net, [of("w1"), of("w2")])
}
