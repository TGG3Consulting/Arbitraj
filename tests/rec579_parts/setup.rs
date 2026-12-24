//! Файл: tests/rec579_parts/setup.rs (модуль бинарника записи tests/rec579.rs)
//! Что делает: решение 579, этап 2 (проект рев.6, заметки судьи — nocex/design.md §11; Р5-Б2, Р6-Н1) — окружение записи:
//! - переменные: ARB_REC_NODE (узел — только через прокси), ARB_REC_WALLET (публичный адрес, ключа нет),
//!   ARB_REC_PLACE (id площадки DEX), ARB_REC_SCENARIO (JSON: settings — [{name, scope: venue | global | dex:<id>,
//!   value}], converts —
//!   [{currency, currency_ticker, base, base_ticker, qty}] для dex_convert_quote, min_attached — сколько пулов ждать);
//! - своя временная SQLite в /tmp/rec579 (каталог пересоздаётся; arb.sqlite и raw-каталог бота не открываются, порт API
//!   не занимается, хранилище секретов — пустой файл в /tmp/rec579);
//! - сам тест пишет bsc.node_http_url = прокси, bsc.pool_events_source = receipts, venue.enabled = да и ключи сценария;
//!   ключи сценария — только из белого списка (keys.rs, Б1 критики этапа 2), область «DEX» одна и только uniswap_v2;
//!   до первого запроса `check`: в базе нет ни одного
//!   ключа вне записанного, bsc.node_ws_url пуст (иначе eth_subscribe мимо прокси, node/ws.rs:78), источник событий —
//!   receipts; иначе — паника;
//! - решение 616: нет обязательного ключа (waits.rs REQUIRED) — паника сразу, со всем списком;
//! - кошелёк «rec» со строкой «DEX ↔ DEX» этой площадки; адрес — wallet/signer_watch.rs (подписи нет).
//!
//! Кто вызывает: tests/rec579.rs.
//! От чего зависит: arb (settings, storage, secrets, venues::bsc_dex::ctx, wallet::signer_watch).
//! Настройки: пишет перечисленные выше — только во временную базу.

use std::collections::BTreeSet;

use alloy_primitives::Address;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::{Entry, Journal};
use arb::venues::bsc_dex::ctx::{Ctx, Place};

/// Каталог записи.
pub const DIR: &str = "/tmp/rec579";

/// Переменные окружения записи.
pub struct Env {
    pub node: String,
    pub wallet: Address,
    pub place: &'static str,
    pub scenario: Value,
    /// sha256 файла сценария (печатается в начале вывода; критик сверяет до выдачи).
    pub scenario_sha256: String,
}

/// Что делает: читает переменные (см. шапку). Паника — не задана или не разбирается (это запись).
pub fn env() -> Env {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("не задана {k}"));
    let place: &'static str = Box::leak(var("ARB_REC_PLACE").into_boxed_str());
    let text = std::fs::read_to_string(var("ARB_REC_SCENARIO")).unwrap();
    Env {
        node: var("ARB_REC_NODE"),
        wallet: var("ARB_REC_WALLET")
            .parse()
            .expect("ARB_REC_WALLET — адрес 0x…"),
        place,
        scenario: serde_json::from_str(&text).expect("ARB_REC_SCENARIO — JSON"),
        scenario_sha256: hex::encode(<sha2::Sha256 as sha2::Digest>::digest(text.as_bytes())),
    }
}

/// Что делает: область ключа сценария. Паника — неизвестная область.
fn scope(s: &str, place: &str) -> Scope {
    match s {
        "venue" => Scope::Venue(place.into()),
        "global" => Scope::Global,
        d if d.starts_with("dex:") => Scope::Dex(d[4..].into()),
        other => panic!("область ключа сценария {other}: venue | global | dex:<id>"),
    }
}

/// Что делает: временная база, журнал, окружение площадки и записанные ключи. Принимает: переменные, адрес прокси.
/// Возвращает: окружение площадки и живой поток журнала (waits.rs). Паника — запись не прошла или ключ отвергнут.
pub async fn ctx(e: &Env, proxy: &str) -> (Ctx, broadcast::Receiver<Entry>) {
    let dir = std::path::Path::new(DIR);
    let db = Db::open(&dir.join("rec.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(256);
    let (jtx, seen) = broadcast::channel(4096);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let venue = Scope::Venue(e.place.into());
    let mut written: BTreeSet<(String, String)> = BTreeSet::new();
    let mut put = |n: String, s: Scope, v: Value| {
        written.insert((n.clone(), format!("{s:?}")));
        (n, s, v)
    };
    let mut all = vec![
        put("bsc.node_http_url".into(), venue.clone(), json!(proxy)),
        put(
            "bsc.pool_events_source".into(),
            venue.clone(),
            json!("receipts"),
        ),
        put("venue.enabled".into(), venue.clone(), json!(true)),
    ];
    let mut dexes = BTreeSet::new();
    let list = e.scenario["settings"]
        .as_array()
        .expect("settings — массив");
    for k in list {
        let n = k["name"].as_str().expect("name").to_string();
        let sc = scope(k["scope"].as_str().expect("scope"), e.place);
        let dex = matches!(&sc, Scope::Dex(_));
        if let Scope::Dex(id) = &sc {
            dexes.insert(id.clone());
        }
        if dex && n == "dex.kind" {
            assert_eq!(k["value"], json!("uniswap_v2"), "§11: одна фабрика V2");
        }
        if let Err(why) = super::keys::admit(&n, dex) {
            panic!("ключ сценария отвергнут: {why}");
        }
        all.push(put(n, sc, k["value"].clone()));
    }
    assert!(
        dexes.len() <= 1,
        "§11: область «DEX» одна, а их {}",
        dexes.len()
    );
    let have: Vec<String> = all.iter().map(|(n, _, _)| n.clone()).collect();
    let missing = super::waits::missing(&have);
    assert!(
        missing.is_empty(),
        "в сценарии нет обязательных настроек ({}): {}",
        missing.len(),
        missing.join(", ")
    );
    for (n, s, v) in all {
        settings
            .set(&n, s, Some(v), "rec579")
            .await
            .unwrap_or_else(|x| panic!("{n}: {x:?}"));
    }
    check(&settings, &written, e.place);
    let a = settings.accounts();
    a.add("rec", "запись", "wallet.rec.key", "wallet:rec", "rec579")
        .await
        .unwrap();
    let row = a
        .row_key(arb::settings::accounts::ROW_DEX_DEX, e.place)
        .to_string();
    a.map_set(&row, Some("rec"), "rec579").await.unwrap();
    let place = Place {
        id: e.place,
        all: Box::leak(vec![e.place].into_boxed_slice()),
    };
    let ctx = Ctx {
        raw: arb::storage::raw_log::RawLog::start(dir.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    };
    (ctx, seen)
}

/// Что делает: проверка до первого запроса (см. шапку). Паника — нарушение.
pub fn check(s: &Store, written: &BTreeSet<(String, String)>, place: &str) {
    for (n, sc, _) in s.all() {
        assert!(
            written.contains(&(n.clone(), format!("{sc:?}"))),
            "во временной базе чужой ключ {n} ({sc:?})"
        );
    }
    let venue = Scope::Venue(place.into());
    let ws = s.get_exact("bsc.node_ws_url", &venue);
    assert!(
        ws.as_ref()
            .is_none_or(|v| v.as_str().is_some_and(|x| x.trim().is_empty())),
        "bsc.node_ws_url задана"
    );
    assert_eq!(
        s.get_exact("bsc.pool_events_source", &venue),
        Some(json!("receipts"))
    );
}
