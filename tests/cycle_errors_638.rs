//! Файл: tests/cycle_errors_638.rs
//! Что проверяет: решение 638-2 — круг DEX ↔ DEX режима кошелька не влияет на сделки «биржа ↔ DEX» той же площадки (живое
//! ядро, настоящая SQLite; кошельки как в tests/core_wallet_pause.rs: w1 — строка bingx, w3 — строка «DEX ↔ DEX»):
//! - серия откатов кругов: на паузе ключ круга и кошелёк w3, площадка и её счётчик ошибок не тронуты, направления биржи
//!   открываются;
//! - исход круга неизвестен (записанная ошибка инцидента 04.12, id 26406173) — пауза только кошелька w3;
//! - успех круга обнуляет счёт своего кошелька, а ошибки площадки от сделок с биржей остаются;
//! - сторож: файлы кругов ядра не зовут учёт ошибок площадки (risk::on_error, risk::on_ok, rules_apply::on_error).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{cycle_errors, cycle_pause, ledger, risk}, settings (accounts), storage.

use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use arb::core::deps::Deps;
use arb::core::risk::{self, Mode, can_open};
use arb::core::types::{Asset, DexAccountId, Direction, VenueId};
use arb::core::{Core, cycle_errors, cycle_pause, ledger};
use arb::gateway::contract::VenueKind;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::accounts::ROW_DEX_DEX;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;

fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

fn dir_of(buy: &str, sell: &str) -> Direction {
    let asset = Asset { chain: None, ticker: "PORTO".into(), contract: None };
    Direction { asset, buy_on: v(buy), sell_on: v(sell) }
}

async fn start(name: &str) -> Core {
    let d = std::env::temp_dir().join(format!("arb-638-2-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let http = reqwest::Client::new();
    let notifier = Notifier { http, settings: settings.clone(), vault, journal: journal.clone() };
    let gw = Registry::new();
    let s = settings.clone();
    let core = Core::start(Deps { gw, settings, journal, notifier, db, changes, buffer: 64, data_dir: d }).await;
    *core.inner.kinds.write().unwrap() = vec![(v("bingx"), VenueKind::Cex), (v("bsc_dex"), VenueKind::Dex)];
    for (n, x) in [
        ("money.min_profit_usd", json!("0.1")),
        ("money.min_profit_pct", json!("0.1")),
        ("money.max_per_trade_usd", json!("50")),
        ("money.max_per_coin_usd", json!("100")),
        ("money.max_in_transit_usd", json!("200")),
        ("risk.max_daily_loss_usd", json!("15")),
        ("risk.min_bnb_balance", json!("0.01")),
        ("signal.route_cooldown_s", json!(60)),
    ] {
        s.set(n, Scope::Global, Some(x), "тест").await.unwrap();
    }
    let dex = || Scope::Venue("bsc_dex".into());
    s.set("dex.gas_ticker", dex(), Some(json!("BNB")), "тест").await.unwrap();
    for scope in [dex(), Scope::Venue("bingx".into())] {
        s.set("risk.max_errors_in_row", scope, Some(json!(3)), "тест").await.unwrap();
    }
    for (id, row) in [("w1", "bingx"), ("w3", ROW_DEX_DEX)] {
        s.accounts().add(id, id, &format!("wallet.{id}.key"), &format!("wallet:{id}"), "тест").await.unwrap();
        s.accounts().map_set(row, Some(id), "тест").await.unwrap();
    }
    core.set_mode(Mode::Running).await;
    core
}

/// Обе стороны «биржа ↔ DEX» открываются, площадка DEX не на паузе.
fn exchange_trades_go_on(core: &Core) {
    for (a, b) in [("bingx", "bsc_dex"), ("bsc_dex", "bingx")] {
        assert_eq!(can_open(core, &dir_of(a, b)), Ok(()), "{a} → {b}");
    }
    assert!(!core.control().venue_paused.contains_key(&v("bsc_dex")));
}

#[tokio::test]
async fn a_series_of_reverted_circles_does_not_stop_exchange_trades() {
    let core = start("series").await;
    let (dex, w3) = (v("bsc_dex"), DexAccountId("w3".into()));
    let circle = dir_of("bsc_dex", "bsc_dex");
    let deal = ledger::open(&core, &circle, json!({}), Decimal::ZERO, Some(w3.clone()));
    exchange_trades_go_on(&core);
    // Одна ошибка сделки с биржей — в счёте площадки; круги её не прибавляют и не стирают.
    risk::on_error(&core, &dex);
    let e = GatewayError::new(ErrorCode::SwapReverted, Some(dex.clone()), "откат в блоке");
    cycle_errors::on_failed(&core, &deal, "k", &e).await;
    assert!(cycle_pause::left(&core, "k").is_some(), "пауза этого круга");
    cycle_errors::ok(&core, &dex, Some(&w3));
    assert_eq!(cycle_errors::count(&core, &dex, "w3"), 0);
    assert_eq!(core.control().errors_in_row.get(&dex), Some(&1), "успех круга ошибок площадки не стирает");
    for _ in 0..3 {
        cycle_errors::on_failed(&core, &deal, "k", &e).await;
    }
    assert_eq!(core.control().errors_in_row.get(&dex), Some(&1), "откаты кругов площадке не считаются");
    exchange_trades_go_on(&core);
    let why = can_open(&core, &circle).unwrap_err();
    assert!(why.contains(cycle_errors::WHY), "круги этим кошельком стоят: {why}");
}

#[tokio::test]
async fn an_unknown_circle_outcome_pauses_only_its_wallet() {
    let core = start("unknown").await;
    let circle = dir_of("bsc_dex", "bsc_dex");
    let deal = ledger::open(&core, &circle, json!({}), Decimal::ZERO, Some(DexAccountId("w3".into())));
    let rows = include_str!("data/bsc_queue_incident_2026-12-04/core_op_errors.jsonl");
    let row = rows.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).find(|r| r["id"] == 26406173).unwrap();
    let data: Value = serde_json::from_str(row["data"].as_str().unwrap()).unwrap();
    let e: GatewayError = serde_json::from_value(data["error"].clone()).unwrap();
    assert_eq!(e.code, ErrorCode::OutcomeUnknown);
    cycle_errors::on_failed(&core, &deal, "k", &e).await;
    exchange_trades_go_on(&core);
    assert!(can_open(&core, &circle).unwrap_err().contains("исход транзакции неизвестен"));
}

#[test]
fn circle_files_do_not_touch_venue_error_counters() {
    let mut seen = 0;
    for f in std::fs::read_dir("src/core").unwrap() {
        let p = f.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if !(name.starts_with("cycle_") || name == "restart_cycle.rs") || !name.ends_with(".rs") {
            continue;
        }
        seen += 1;
        let text = std::fs::read_to_string(&p).unwrap();
        for l in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
            for bad in ["risk::on_error(", "risk::on_ok(", "rules_apply::on_error("] {
                assert!(!l.contains(bad), "{name}: {bad} — учёт ошибок площадки (638-2)");
            }
        }
    }
    assert!(seen > 20, "файлы кругов не найдены");
}
