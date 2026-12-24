//! Файл: tests/wallet_address_622_common/mod.rs
//! Что делает: стенд решения 622 (К23) — состояние API, ядро и адаптер DEX на настоящей SQLite в папке теста; повторный
//! start на той же папке — «перезапуск» с закрытыми секретами.
//! Ключ — официальный тестовый вектор Hardhat Network, счёт #0; другой адрес — из примера EIP-155.
//! Узел-петля и подписка на рынок — market.rs.
//! Кто вызывает: tests/wallet_address_622.rs, wallet_address_622_base.rs, wallet_address_622_gate.rs.
#![allow(dead_code, unused_imports)]

mod market;

pub use market::*;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arb::api::state::AppState;
use arb::api::wallet_address;
use arb::api::wallets::{self, AddBody};
use arb::core::Core;
use arb::core::deps::Deps;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::secrets::{Vault, crypto::KdfParams};
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::parts::Parts;
use axum::Json;
use axum::extract::State;
use serde_json::json;
use tokio::sync::{Notify, broadcast};
use zeroize::Zeroizing;

pub const KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
pub const ADDR: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266";
/// Адрес ключа из примера EIP-155 (0x4646…46).
pub const OTHER: &str = "0x9d8A62f656a8d1615C1294fd71e9CFb3E4855A4F";

pub fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("arb-622-addr-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn pw() -> Zeroizing<String> {
    Zeroizing::new("pw".into())
}

/// Состояние API с площадкой bsc_dex на папке `d`; секреты закрыты.
pub async fn start(d: &Path) -> (AppState, Parts) {
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (journal_live, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), journal_live.clone());
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    for (k, v) in [("security.kdf_memory_kib", 64), ("security.kdf_iterations", 1), ("security.kdf_parallelism", 1)] {
        settings.set(k, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
    let vault = Vault::locked(d.join("secrets.enc"));
    let http = reqwest::Client::new();
    let p = Parts::new(Ctx {
        settings: settings.clone(),
        vault: vault.clone(),
        http: http.clone(),
        journal: journal.clone(),
        raw: RawLog::start(d.join("raw"), settings.clone()),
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
    });
    let registry = Registry::new();
    registry.register(Arc::new(BscDex::of(p.clone()))).await;
    let notifier =
        Notifier { http: http.clone(), settings: settings.clone(), vault: vault.clone(), journal: journal.clone() };
    let core = Core::start(Deps {
        gw: registry.clone(),
        settings: settings.clone(),
        journal: journal.clone(),
        notifier: notifier.clone(),
        db: db.clone(),
        changes: changes.clone(),
        buffer: 64,
        data_dir: d.to_path_buf(),
    })
    .await;
    let secrets_wake = Arc::new(Notify::new());
    let st = AppState { db, settings, journal, registry, vault, notifier, http, changes, journal_live, core, secrets_wake };
    (st, p)
}

/// Первый запуск: ключ введён, кошелёк привязан к строке «пробы», адрес записан. Возвращает: id кошелька.
pub async fn first(d: &Path) -> String {
    let (st, _) = start(d).await;
    st.vault.create(pw(), KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 }).await.unwrap();
    let body = AddBody { name: "Пробы".into(), key: Zeroizing::new(KEY.into()), password: pw() };
    let w = wallets::add(State(st.clone()), Json(body)).await.ok().unwrap().0;
    let id = w["id"].as_str().unwrap().to_string();
    let a = st.settings.accounts();
    a.map_set("probe", Some(&id), "тест").await.unwrap();
    wallet_address::check(&st).await;
    assert_eq!(a.wallet(&id).unwrap().address.as_deref(), Some(ADDR));
    in_base(d).await;
    id
}

/// Ждёт адрес в базе (≤ 5 с): wallets::add сверяет своей задачей — память верна сразу, запись в базу ложится позже, и
/// «перезапуск» или foreign до неё дали бы другую базу.
async fn in_base(d: &Path) {
    let c = rusqlite::Connection::open(d.join("t.sqlite")).unwrap();
    let saved = || c.query_row("SELECT address FROM dex_wallets", [], |r| r.get::<_, Option<String>>(0)).unwrap();
    let wait = async {
        while saved().as_deref() != Some(ADDR) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait).await.expect("адрес не записан в базу");
}

/// Адрес в базе — от другого ключа (база и файл секретов разных кошельков).
pub fn foreign(d: &Path) {
    let c = rusqlite::Connection::open(d.join("t.sqlite")).unwrap();
    assert_eq!(c.execute("UPDATE dex_wallets SET address = ?1", [OTHER]).unwrap(), 1);
}
