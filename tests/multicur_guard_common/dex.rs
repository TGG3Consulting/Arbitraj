//! Файл: tests/multicur_guard_common/dex.rs
//! Что делает: настоящий адаптер bsc_dex без узла и секретов — ордер доходит до решения «чем исполнять» и отвечает отказом с причиной.
//! Кто вызывает: tests/multicur_guard_770.rs. От чего зависит: arb::venues::bsc_dex, arb::settings, arb::storage.

use arb::core::types::*;
use arb::gateway::contract::Venue;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use serde_json::json;

pub async fn dex(name: &str, account: Option<&str>) -> BscDex {
    let dir = std::env::temp_dir().join(format!("arb-770-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = tokio::sync::broadcast::channel(64);
    let (jtx, _) = tokio::sync::broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    for (name, val) in [("dex.gas_ticker", json!("BNB")), ("venue.quote_asset", json!("USDT")), ("dex.chain", json!("bsc")), ("dex.swap_mode", json!("direct"))] {
        settings.set(name, Scope::Venue("bsc_dex".into()), Some(val), "тест").await.unwrap();
    }
    BscDex::new(Ctx {
        raw: RawLog::start(dir.clone(), settings.clone()),
        settings,
        vault: arb::secrets::Vault::locked(dir.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: Place::BSC,
        chains: Default::default(),
        account: account.map(str::to_string),
        index: Default::default(),
    })
}

/// Ответ на ордер по запросу `req` с маршрутом `mode` (None — без маршрута).
pub async fn order(x: &BscDex, mut req: TradeRequest, mode: Option<RouteMode>) -> String {
    req.venue = VenueId("bsc_dex".into());
    req.route = mode.map(|mode| DexRoute { mode, legs: vec![], block: 0, gas_units: 0, executable: true, exec_note: None });
    match x.trade(req).await {
        Ok(r) => format!("исполнен {}", r.filled_qty),
        Err(e) => format!("{:?}: {}", e.code, e.message),
    }
}
