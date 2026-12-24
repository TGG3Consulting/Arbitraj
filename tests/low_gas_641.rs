//! Файл: tests/low_gas_641.rs
//! Что проверяет: решение 641 — «мало монеты газа» (risk.low_bnb) уходит один раз на нехватку кошелька (живое ядро, настоящий
//! адаптер bsc_dex на локальном узле, отвечающем eth_getBalance, Telegram — tests/bot_api_613_common). Отказы — тем же текстом и
//! тем же вызовом, что у предпроверки (precheck.rs bnb_enough, gas_ticker.rs low_gas_text, Deps::notify):
//! - десятки отказов подряд — одно сообщение с именем кошелька; остаток потрачен дальше — второго нет; другой кошелёк — своё;
//! - газ пополнен (это увидела сверка) и снова кончился — ещё одно;
//! - сообщение ждало темпа чата, а запас изменён или газ пополнен — не уходит; новая нехватка — уходит;
//! - причина не про остаток — одно до сверки; сбой Telegram или полная очередь уведомлений — следующий отказ говорит снова;
//! - очередь узла занята — чтение остатка перед отправкой ждёт не дольше http.timeout_ms, сообщение уходит; поиск кошелька по
//!   остатку срока не имеет: сообщение приходит, когда узел дошёл до чтения (641-3).
//!
//! Ключи кошельков — общеизвестные тестовые. Кто вызывает: cargo test.
//! От чего зависит: arb::{core, notify, venues::bsc_dex}, tests/bot_api_613_common, axum.

mod bot_api_613_common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{Json, Router, routing::post};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

use arb::core::deps::Deps;
use arb::core::types::{Balance, DexAccountId, VenueId};
use arb::core::{Core, gas_ticker, low_gas, precheck};
use arb::gateway::registry::Registry;
use arb::gateway::urgency::{Urgency, scope};
use arb::notify::dispatch::Notifier;
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use bot_api_613_common::{Calls, bot_api};

/// (кошелёк, ключ, адрес).
const WALLETS: [(&str, &str, &str); 2] = [
    ("w1", "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80", "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"),
    ("w2", "59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d", "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"),
];

struct Bot {
    core: Core,
    calls: Calls,
    /// Адрес кошелька → остаток, wei.
    gas: Arc<Mutex<HashMap<String, u128>>>,
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn wei(s: &str) -> u128 {
    (d(s) * d("1000000000000000000")).normalize().to_string().parse().unwrap()
}

async fn start(name: &str, reserve: &str) -> Bot {
    let dir = std::env::temp_dir().join(format!("arb-641-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let vault = arb::secrets::Vault::locked(dir.join("secrets.enc"));
    let (pw, kdf) = (|| Zeroizing::new("pw".to_string()), || KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 });
    vault.create(pw(), kdf()).await.unwrap();
    vault.change(pw(), arb::secrets::TELEGRAM_BOT_TOKEN, Some(Zeroizing::new("1:t".into())), kdf()).await.unwrap();

    let gas: Arc<Mutex<HashMap<String, u128>>> = Default::default();
    let known = gas.clone();
    let node = move |Json(b): Json<Value>| {
        let r = match b["method"].as_str().unwrap_or_default() {
            "eth_chainId" => json!("0x38"),
            "eth_getBalance" => {
                let who = b["params"][0].as_str().unwrap().to_lowercase();
                json!(format!("{:#x}", known.lock().unwrap().get(&who).copied().unwrap_or_default()))
            }
            _ => Value::Null,
        };
        async move { Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": r})) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(node))).await.unwrap() });
    let (tg, calls) = bot_api().await;
    let dex = || Scope::Venue("bsc_dex".into());
    for (n, scope, v) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(5000)),
        ("http.max_body_bytes", Scope::Global, json!(100_000)),
        ("notify.telegram_api_url", Scope::Global, json!(tg)),
        ("notify.telegram_chat", Scope::Global, json!(format!("641{name}"))),
        ("notify.event.enabled", Scope::Event(low_gas::CODE.into()), json!(true)),
        ("notify.event.enabled", Scope::Event("risk.stop".into()), json!(true)),
        ("risk.min_bnb_balance", dex(), json!(reserve)),
        ("dex.gas_ticker", dex(), json!("BNB")),
        ("dex.evm_chain_id", dex(), json!(56)),
        ("bsc.node_http_url", dex(), json!(url)),
        ("bsc.node_http_rps", dex(), json!(1000)),
    ] {
        settings.set(n, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
    for (id, key, _) in WALLETS {
        let secret = format!("wallet.{id}.key");
        vault.change(pw(), &secret, Some(Zeroizing::new(key.into())), kdf()).await.unwrap();
        settings.accounts().add(id, &format!("Кошелёк {id}"), &secret, &format!("bsc_dex:{id}"), "тест").await.unwrap();
    }
    let ctx = Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: reqwest::Client::new(),
        journal: journal.clone(),
        raw: RawLog::start(dir.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
    };
    let gw = Registry::new();
    gw.register(Arc::new(arb::venues::bsc_dex::BscDex::new(ctx))).await;
    let http = reqwest::Client::new();
    let notifier = Notifier { http, settings: settings.clone(), vault, journal: journal.clone() };
    let core = Core::start(Deps { gw, settings, journal, notifier, db, changes, buffer: 64, data_dir: dir }).await;
    tokio::time::sleep(Duration::from_millis(200)).await; // задача сверки начала работу (low_gas.rs serve)
    Bot { core, calls, gas }
}

impl Bot {
    fn put(&self, w: usize, have: &str) {
        self.gas.lock().unwrap().insert(WALLETS[w].2.into(), wei(have));
    }

    async fn set(&self, name: &str, scope: Scope, v: Value) {
        self.core.inner.deps.settings.set(name, scope, Some(v), "тест").await.unwrap();
    }

    /// Отказ кандидата: газа `have` мало для запаса `min` и сделки `need`.
    async fn refuse(&self, have: &str, min: &str, need: &str) {
        self.say(&precheck::bnb_enough("bsc_dex", "BNB", d(have), d(min), d(need)).unwrap_err()).await;
    }

    async fn say(&self, why: &str) {
        let (deps, v) = (&self.core.inner.deps, VenueId("bsc_dex".into()));
        let note = gas_ticker::low_gas_text(&deps.settings, &v, why);
        deps.notify(low_gas::CODE, Some(&v.0), &note).await;
    }

    /// Круг сверки: остаток кошелька прочитан.
    fn round(&self, w: usize, have: &str) -> Result<(), String> {
        let (v, id) = (VenueId("bsc_dex".into()), WALLETS[w].0);
        let row = Balance { venue: v.clone(), asset: "BNB".into(), free: d(have), locked: Decimal::ZERO };
        low_gas::round(&self.core, &v, Some(&DexAccountId(id.into())), &format!("bsc_dex «Кошелёк {id}»"), &[row])
    }

    /// Очередь узла: темп `rps` запросов в секунду, впереди `n` чтений; срок одного запроса — 1 с.
    async fn busy_node(&self, rps: u64, n: usize) {
        let v = VenueId("bsc_dex".into());
        let gw = self.core.inner.deps.gw.get_as(&v, Some(&DexAccountId("w1".into()))).await.unwrap();
        assert!(gw.balance("BNB").await.unwrap().is_some());
        self.set("http.timeout_ms", Scope::Global, json!(1000)).await;
        self.set("bsc.node_http_rps", Scope::Venue(v.0), json!(rps)).await;
        for _ in 0..n {
            let gw = gw.clone();
            tokio::spawn(scope(Urgency::Check, async move { gw.balance("BNB").await.is_ok() }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    fn told(&self) -> Vec<String> {
        let all = self.calls.lock().unwrap();
        all.iter().map(|(_, p)| p.to_string()).filter(|t| t.contains("Мало BNB на газ")).collect()
    }

    /// Ждёт, пока сообщений станет `n`, и ещё 400 мс — лишних нет.
    async fn expect(&self, n: usize, why: &str) {
        for _ in 0..250 {
            if self.told().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(self.told().len(), n, "{why}: {:?}", self.told());
    }
}

#[tokio::test]
async fn one_notice_per_wallet_and_shortage() {
    let b = start("once", "0.005").await;
    b.put(0, "0.005027");
    b.put(1, "1");
    for i in 1..=40 {
        b.refuse("0.005027", "0.005", &format!("0.0000{}", 95 + i % 4)).await;
    }
    b.expect(1, "сорок отказов — одно").await;
    assert!(b.told()[0].contains("Кошелёк w1"), "{:?}", b.told());
    // Остаток ушёл ниже — та же нехватка.
    b.put(0, "0.004");
    b.refuse("0.004", "0.005", "0.0001").await;
    b.refuse("0.004", "0.005", "0.0002").await;
    b.expect(1, "нехватка та же").await;
    // Второй кошелёк — своё сообщение.
    b.put(1, "0.0031");
    b.refuse("0.0031", "0.005", "0.0001").await;
    b.expect(2, "другой кошелёк").await;
    assert!(b.told()[1].contains("Кошелёк w2"), "{:?}", b.told());
    // Сверка видит ту же нехватку — молчит; пополнен и снова кончился — ещё одно.
    assert!(b.round(0, "0.004").is_err());
    b.expect(2, "сверка о том же").await;
    assert_eq!(b.round(0, "0.02"), Ok(()));
    b.put(0, "0.0049");
    b.refuse("0.0049", "0.005", "0.0001").await;
    b.expect(3, "хватало и снова не хватило").await;
}

#[tokio::test]
async fn a_waiting_notice_that_became_wrong_is_not_sent() {
    let b = start("late", "0.005").await;
    b.set("notify.chat_min_interval_ms", Scope::Global, json!(2000)).await;
    let dex = || Scope::Venue("bsc_dex".into());
    // Чат занят: наше сообщение ждёт темпа.
    let busy = async || {
        b.core.inner.deps.notify("risk.stop", Some("bsc_dex"), "другое сообщение").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    b.put(0, "0.004");
    busy().await;
    b.refuse("0.004", "0.005", "0.0001").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.set("risk.min_bnb_balance", dex(), json!("0.001")).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    b.expect(0, "запас исправлен, пока ждало").await;

    b.set("risk.min_bnb_balance", dex(), json!("0.005")).await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    busy().await;
    b.refuse("0.004", "0.005", "0.0001").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.put(0, "0.5");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    b.expect(0, "газ пополнен, пока ждало").await;

    // Неотправленное — не «сказано»: новая нехватка уходит. Устаревший отказ (остаток уже другой) — нет.
    b.refuse("0.004", "0.005", "0.0001").await;
    b.put(0, "0.0045");
    b.refuse("0.0045", "0.005", "0.0001").await;
    b.expect(1, "новая нехватка").await;
    assert!(b.told()[0].contains("0.0045"), "{:?}", b.told());
}

#[tokio::test]
async fn other_reasons_and_a_lost_notice() {
    let b = start("other", "0.005").await;
    for i in 0..10 {
        b.say(&format!("bsc_dex: балансы: узел не ответил за {i} мс")).await;
    }
    b.expect(1, "одна причина — одно").await;
    assert_eq!(b.round(0, "1"), Ok(()));
    b.say("bsc_dex: балансы: узел не ответил за 7 мс").await;
    b.expect(2, "сверка остаток прочитала, сбой — снова").await;

    // Telegram недоступен: сообщение не ушло — следующий отказ скажет снова.
    let url = b.core.inner.deps.settings.text("notify.telegram_api_url", Default::default()).unwrap();
    b.set("notify.telegram_api_url", Scope::Global, json!("http://127.0.0.1:1")).await;
    b.put(0, "0.004");
    b.refuse("0.004", "0.005", "0.0001").await;
    b.expect(2, "Telegram недоступен").await;
    b.set("notify.telegram_api_url", Scope::Global, json!(url)).await;
    b.refuse("0.004", "0.005", "0.0001").await;
    b.expect(3, "не ушедшее сказано снова").await;
}

#[tokio::test]
async fn a_full_queue_does_not_silence_the_wallet() {
    let b = start("full", "0.005").await;
    b.set("notify.chat_min_interval_ms", Scope::Global, json!(1500)).await;
    b.put(0, "0.004");
    // Первое уходит, второе ждёт темпа и держит единственное место очереди.
    for _ in 0..2 {
        b.core.inner.deps.notify("risk.stop", Some("bsc_dex"), "другое сообщение").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    b.set("notify.queue_max", Scope::Global, json!(1)).await;
    assert!(b.round(0, "0.004").is_err());
    arb::notify::queue::idle().await;
    b.expect(0, "очередь была полна").await;
    b.set("notify.queue_max", Scope::Global, json!(100)).await;
    b.refuse("0.004", "0.005", "0.0001").await;
    b.expect(1, "потерянное сказано снова").await;
}

#[tokio::test]
async fn a_busy_node_queue_does_not_hold_the_notice() {
    let b = start("node", "0.005").await;
    b.put(0, "0.004");
    b.busy_node(1, 60).await;
    let from = std::time::Instant::now();
    assert!(b.round(0, "0.004").is_err());
    b.expect(1, "очередь узла занята").await;
    assert!(from.elapsed() < Duration::from_secs(4), "{:?}", from.elapsed());
}

#[tokio::test]
async fn a_busy_node_queue_does_not_lose_the_wallet() {
    let b = start("find", "0.005").await;
    // Остаток между запасом и «запас + газ сделки»: сверка о нём молчит, сказать может только отказ.
    b.put(0, "0.005027");
    assert_eq!(b.round(0, "0.005027"), Ok(()));
    b.busy_node(10, 30).await;
    let from = std::time::Instant::now();
    b.refuse("0.005027", "0.005", "0.00009539").await;
    b.expect(1, "поиск кошелька оборван").await;
    assert!(from.elapsed() > Duration::from_secs(1), "сцена: очередь узла не была занята");
}
