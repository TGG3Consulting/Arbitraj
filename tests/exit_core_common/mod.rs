//! Файл: tests/exit_core_common/mod.rs
//! Что делает: настоящее ядро на SQLite во временной папке с допуском guard.exit_gap_pct = 0.5 и вызов
//! исполнителя из записи узла — тесты решения 609.
//! Кто вызывает: tests/{exit_tax_609, exit_tax_review_609, exit_native_609}.rs.
//! От чего зависит: arb::core, arb::settings, arb::storage, arb::notify. Моков нет.
#![allow(dead_code)]

use alloy::sol_types::SolCall;
use alloy_primitives::Address;
use arb::core::Core;
use arb::core::deps::Deps;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::{scope::Scope, store::Store};
use arb::storage::{db::Db, journal::Journal};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::executor::abi::ArbExecutor;
use arb::venues::bsc_dex::exec::executor::call::ExecCall;
use serde_json::{Value, json};
use tokio::sync::broadcast;

pub async fn start(name: &str) -> (Core, Store, Journal) {
    let dir = std::env::temp_dir().join(format!("arb-exit-609-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), broadcast::channel(64).0);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let vault = arb::secrets::Vault::locked(dir.join("secrets.enc"));
    let (s, j) = (settings.clone(), journal.clone());
    let notifier = Notifier { http: reqwest::Client::new(), settings, vault, journal };
    let (settings, journal) = (s.clone(), j.clone());
    let gw = Registry::new();
    let deps = Deps { gw, settings, journal, notifier, db, changes, buffer: 64, data_dir: dir };
    let core = Core::start(deps).await;
    s.set("guard.exit_gap_pct", Scope::Global, Some(json!("0.5")), "тест").await.unwrap();
    (core, s, j)
}

/// Вызов исполнителя из записи и события его пробы.
pub fn sale(row: &Value) -> (ExecCall, Address, CallResult) {
    let at = |k: &str| row[k].as_str().unwrap().parse::<Address>().unwrap();
    let input: alloy_primitives::Bytes = row["calls"][0]["input"].as_str().unwrap().parse().unwrap();
    let c = ArbExecutor::executeCall::abi_decode(&input).unwrap();
    let call = ExecCall {
        executor: at("caller"),
        token_in: c.tokenIn,
        amount_in: c.amountIn,
        token_out: c.tokenOut,
        min_out: c.minOut,
        deadline: c.deadline,
        steps: c.steps,
        first_step_llamma: false,
        native: None,
        gated: vec![],
    };
    (call, at("wallet"), serde_json::from_value(row["answer"][0].clone()).unwrap())
}
