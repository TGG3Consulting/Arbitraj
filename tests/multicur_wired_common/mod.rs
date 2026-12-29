//! Файл: tests/multicur_wired_common/mod.rs
//! Что делает: решение 770 — ядро с настоящим адаптером BingX: справочник пар и кадры — записи (tests/data/two_quotes_2026-12-29, кадры пары
//! обмена — swap_quotes_2026-12-29). Справочник сетей СОСТАВЛЕН: строки RWA записи BingX под именем LINK — в записи сетей LINK нет.
//! Кто вызывает: tests/multicur_wired_770.rs, tests/multicur_k_wired_770.rs, tests/multicur_k_stop_770.rs.
//! От чего зависит: tests/multicur_pairs_common, tests/multicur_registry_common, arb::core.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use arb::core::Core;
use arb::core::deps::Deps;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::scope::Scope;
use serde_json::{Value, json};

use crate::multicur_pairs_common::{Shop, listing, live};
use crate::multicur_registry_common::{networks, v};

/// Ядро с настоящим BingX: монета LINK, основная валюта биржи и валюта сети — `main`, справочник пар — `rows`.
pub async fn wired(test: &str, main: &str, rows: Vec<Value>) -> (Core, Shop) {
    let s = live(test, "bingx").await;
    listing(&s.e, "bingx", rows);
    s.set("venue.quote_asset", json!(main)).await;
    for (k, x) in [("venue.enabled", json!(true)), ("venue.bsc_network", json!("BEP20")), ("venue.symbols_stale_s", json!(3600))] {
        s.set(k, x).await;
    }
    let net = Scope::Venue("bsc_dex".into());
    s.e.settings.set("dex.net_currency", net, Some(json!(main)), "тест").await.unwrap();
    let gw = Registry::new();
    gw.register(s.x.clone()).await;
    let notifier = Notifier { http: reqwest::Client::new(), settings: s.e.settings.clone(), vault: s.e.vault.clone(), journal: s.e.journal.clone() };
    let core = Core::start(Deps {
        gw,
        settings: s.e.settings.clone(),
        journal: s.e.journal.clone(),
        notifier,
        db: s.e.db.clone(),
        changes: s.e.changes.clone(),
        buffer: 1024,
        data_dir: s.e.dir.clone(),
    })
    .await;
    name(&core, "LINK");
    (core, s)
}

/// Имя единственной монеты в справочнике сетей биржи; адрес прежний.
pub fn name(core: &Core, ticker: &str) {
    let mut rows = networks()[&v("bingx")].to_vec();
    rows.retain(|i| ["RWA", "USDT"].contains(&i.asset.ticker.as_str()));
    rows.iter_mut().filter(|i| i.asset.ticker == "RWA").for_each(|i| i.asset.ticker = ticker.into());
    core.inner.networks.write().unwrap().insert(v("bingx"), Arc::new(rows));
    core.request_rebuild();
}

pub async fn list(s: &Shop, all: Value) {
    s.set("venue.quote_list", all).await;
}

/// Ждёт условие. Принимает: что ждём — для текста.
pub async fn until(what: &str, s: &Shop, ok: impl Fn() -> bool) {
    for _ in 0..1000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}; отправлено: {:?}", s.sent.lock().unwrap());
}
