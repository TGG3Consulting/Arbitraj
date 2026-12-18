//! Файл: tests/dexdex_trade_class.rs
//! Что делает: решения 570, 572 (этап 2 DEX ↔ DEX, В3, Д1, Н13 — venues/bsc_dex/parts_universe.rs):
//! (1) окружение сделки и котировки цикла вселенной (Parts::trade_ctx) — РЫНОЧНАЯ очередь: запрос Trade берёт место в
//!     рыночной очереди (её темп задан), держит уступку узла (счётчик площадки) и в очередь служб не попадает;
//! (2) окружение служб (service_of / Parts::service_ctx) — своя очередь (темп dex_dex.universe_rps), тот же счётчик
//!     уступки (Arc площадки), свой резервный узел: удержание на резервном после сбоя служб не переводит рынок (Д1);
//! (3) Parts::universe создаётся один раз и засеян рынком (peer — рыночный реестр).
//! Запросы к узлу не уходят: `send` — будущее теста; настройки — настоящая SQLite во временной папке.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{parts, parts_universe, node::{pace, failover}}, arb::gateway::urgency.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::json;
use tokio::sync::{Notify, broadcast};

use arb::gateway::urgency::{self, Urgency};
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::node::failover::{Link, Node};
use arb::venues::bsc_dex::node::pace;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::parts_universe::service_of;

/// Рыночное окружение площадки bsc_dex: темп рынка и служб, основной и резервный узел, удержание на резервном.
async fn market(tag: &str) -> Ctx {
    let d = std::env::temp_dir().join(format!("arb-dexdex-tc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let c = Ctx {
        raw: RawLog::start(d.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: arb::venues::bsc_dex::ctx::Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    };
    let v = Scope::Venue("bsc_dex".into());
    for (name, val) in [
        ("bsc.node_http_rps", json!(1000)),
        ("dex_dex.universe_rps", json!(500)),
        ("bsc.node_http_url", json!("http://127.0.0.1:8545")),
        ("bsc.node_http_url_backup", json!("http://127.0.0.1:8546")),
        ("bsc.node_backup_hold_s", json!(60)),
    ] {
        c.settings.set(name, v.clone(), Some(val), "тест").await.unwrap();
    }
    c
}

#[tokio::test]
async fn cycle_trade_uses_market_queue_with_trade_class() {
    let m = market("trade").await;
    let p = Parts::new(m.clone());
    let s = p.service_ctx();
    let t = p.trade_ctx();
    assert!(t.service.is_none() && s.service.is_some());
    // Счётчик уступки — один Arc площадки у всех трёх окружений.
    assert!(Arc::ptr_eq(&m.urgent, &s.urgent) && Arc::ptr_eq(&m.urgent, &t.urgent));
    let rel = Arc::new(Notify::new());
    let task = {
        let (t, rel) = (t.clone(), rel.clone());
        tokio::spawn(urgency::scope(Urgency::Trade, async move {
            pace::run(&t, 1, || {
                let rel = rel.clone();
                async move {
                    rel.notified().await;
                    Ok(())
                }
            })
            .await
        }))
    };
    for _ in 0..200 {
        if m.urgent.load(Ordering::Acquire) == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(m.urgent.load(Ordering::Acquire), 1, "сделка цикла не держит уступку узла");
    rel.notify_one();
    task.await.unwrap().unwrap();
    assert_eq!(m.urgent.load(Ordering::Acquire), 0);
    // Место взято в рыночной очереди (её темп — bsc.node_http_rps), очередь служб не тронута.
    assert_eq!(t.pace.rate(), 1000.0);
    assert_eq!(s.pace.rate(), 0.0);
    // Запрос служб — своя очередь, свой темп.
    pace::run(&s, 5, || async { Ok(()) }).await.unwrap();
    assert_eq!(s.pace.rate(), 500.0);
    assert_eq!(m.pace.rate(), 1000.0);
}

#[tokio::test]
async fn service_failover_does_not_move_market() {
    let m = market("failover").await;
    let s = service_of(&m);
    s.failover.trip(&s, Link::Http, "тест: сбой тяжёлой пачки служб").await;
    let first = |c: &Ctx| c.failover.urls(c, Link::Http).unwrap()[0].0;
    assert_eq!(first(&s), Node::Backup, "удержание служб не сработало");
    assert_eq!(first(&m), Node::Main, "сбой служб перевёл рынок на резервный узел");
}

#[tokio::test]
async fn universe_is_built_once_and_seeded_by_market() {
    let m = market("parts").await;
    let p = Parts::new(m);
    let a = p.universe();
    let b = p.clone().universe();
    assert!(Arc::ptr_eq(&a.status, &b.status), "вселенная создана дважды");
    assert!(a.reg.peer().is_some(), "вселенная не засеяна рыночным реестром");
    assert!(p.service_ctx().service.is_some());
}
