//! Файл: tests/quote542_common/mod.rs
//! Что делает: общее окружение тестов решения 542 (валюта справочника пар биржи): хранилище настроек во временной
//! папке (SQLite), запертый сейф, журнал, запись сырых сообщений и окружения (Ctx) адаптеров всех 14 бирж — без сети
//! и секретов; запись настроек площадки.
//! Кто вызывает: tests/symbols_quote_542.rs, tests/symbols_quote_542_all.rs.
//! От чего зависит: arb::settings, arb::storage, arb::secrets, arb::venues::*::ctx.

#![allow(dead_code)]

use std::path::PathBuf;

use serde_json::Value;
use tokio::sync::broadcast;

use arb::secrets::Vault;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;

/// Окружение теста.
pub struct Env {
    pub settings: Store,
    pub vault: Vault,
    pub journal: Journal,
    pub raw: RawLog,
    pub dir: PathBuf,
}

/// Новое окружение в своей временной папке. Принимает: метку теста. Паника — нет SQLite (тест не может идти).
pub async fn env(tag: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("arb-q542-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let vault = Vault::locked(dir.join("secrets.enc"));
    let raw = RawLog::start(dir.join("raw"), settings.clone());
    Env {
        settings,
        vault,
        journal,
        raw,
        dir,
    }
}

/// Задать настройку площадки. Паника — хранилище отказало (тест неверен).
pub async fn set(e: &Env, venue: &str, name: &str, v: Value) {
    e.settings
        .set(name, Scope::Venue(venue.to_string()), Some(v), "тест")
        .await
        .unwrap();
}

/// Окружение адаптера: все биржи с полями settings, vault, http, journal, raw (и taps у тех, где он есть).
macro_rules! ctx_plain {
    ($e:expr, $m:ident) => {
        arb::venues::$m::ctx::Ctx {
            settings: $e.settings.clone(),
            vault: $e.vault.clone(),
            http: reqwest::Client::new(),
            journal: $e.journal.clone(),
            raw: $e.raw.clone(),
        }
    };
}
macro_rules! ctx_taps {
    ($e:expr, $m:ident) => {
        arb::venues::$m::ctx::Ctx {
            settings: $e.settings.clone(),
            vault: $e.vault.clone(),
            http: reqwest::Client::new(),
            journal: $e.journal.clone(),
            raw: $e.raw.clone(),
            taps: Default::default(),
        }
    };
}

/// Окружение адаптера gate на хранилище теста. Ошибок нет.
pub fn gate(e: &Env) -> arb::venues::gate::ctx::Ctx {
    ctx_taps!(e, gate)
}
/// Окружение адаптера binance на хранилище теста. Ошибок нет.
pub fn binance(e: &Env) -> arb::venues::binance::ctx::Ctx {
    ctx_taps!(e, binance)
}
/// Окружение адаптера bingx на хранилище теста. Ошибок нет.
pub fn bingx(e: &Env) -> arb::venues::bingx::ctx::Ctx {
    ctx_taps!(e, bingx)
}
/// Окружение адаптера kucoin на хранилище теста. Ошибок нет.
pub fn kucoin(e: &Env) -> arb::venues::kucoin::ctx::Ctx {
    ctx_taps!(e, kucoin)
}
/// Окружение адаптера mexc на хранилище теста. Ошибок нет.
pub fn mexc(e: &Env) -> arb::venues::mexc::ctx::Ctx {
    ctx_taps!(e, mexc)
}
/// Окружение адаптера bitget на хранилище теста. Ошибок нет.
pub fn bitget(e: &Env) -> arb::venues::bitget::ctx::Ctx {
    ctx_plain!(e, bitget)
}
/// Окружение адаптера coinex на хранилище теста. Ошибок нет.
pub fn coinex(e: &Env) -> arb::venues::coinex::ctx::Ctx {
    ctx_plain!(e, coinex)
}
/// Окружение адаптера htx на хранилище теста. Ошибок нет.
pub fn htx(e: &Env) -> arb::venues::htx::ctx::Ctx {
    ctx_plain!(e, htx)
}
/// Окружение адаптера okx на хранилище теста. Ошибок нет.
pub fn okx(e: &Env) -> arb::venues::okx::ctx::Ctx {
    ctx_plain!(e, okx)
}
/// Окружение адаптера phemex на хранилище теста. Ошибок нет.
pub fn phemex(e: &Env) -> arb::venues::phemex::ctx::Ctx {
    ctx_plain!(e, phemex)
}
/// Окружение адаптера poloniex на хранилище теста. Ошибок нет.
pub fn poloniex(e: &Env) -> arb::venues::poloniex::ctx::Ctx {
    ctx_plain!(e, poloniex)
}
/// Окружение адаптера xt на хранилище теста. Ошибок нет.
pub fn xt(e: &Env) -> arb::venues::xt::ctx::Ctx {
    ctx_plain!(e, xt)
}
/// Окружение адаптера bybit на хранилище теста. Ошибок нет.
pub fn bybit(e: &Env) -> arb::venues::bybit::ctx::Ctx {
    let c = reqwest::Client::new();
    arb::venues::bybit::ctx::Ctx::new(
        e.settings.clone(),
        e.vault.clone(),
        c,
        e.journal.clone(),
        e.raw.clone(),
    )
}
/// Окружение адаптера kraken на хранилище теста. Ошибок нет.
pub fn kraken(e: &Env) -> arb::venues::kraken::ctx::Ctx {
    let c = reqwest::Client::new();
    arb::venues::kraken::ctx::Ctx::new(
        e.settings.clone(),
        e.vault.clone(),
        c,
        e.journal.clone(),
        e.raw.clone(),
    )
}
