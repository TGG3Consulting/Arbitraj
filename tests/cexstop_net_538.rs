//! Файл: tests/cexstop_net_538.rs
//! Что делает: решение 538 (продолжение варианта «Б» шага 10, изоляция сетей 516/534) — правило шлюза «стоп всё»
//! от ошибки биржи: (1) процесс «BSC + Base» (новая база), у биржи venue.account_chain = base — стоп только base
//! (Risk.chain_off с отметкой Risk.chain_rule на эту биржу), BSC торгует; снятие — «Старт base» и общий «Старт»
//! (общий снимает и отметки); (2) биржа без venue.account_chain — общий «Стоп», как раньше; (3) venue.account_chain —
//! сеть не из процесса — общий «Стоп»; (4) процесс с одной сетью — общий «Стоп»; (5) старая база (живая база BSC) —
//! общий «Стоп», настройка не читается. Автоснятие проверкой подключения (auto_resume.rs → rules_stop_net::lift) — тот
//! же код, что у площадки DEX (решение 536): проверка подключения требует адаптера в реестре шлюза, в тесте его нет
//! (моков нет).
//! Ядро t533_common (SQLite во временной папке, метка новой базы).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (rules_apply, chain_run, risk), arb::gateway (errors, rules), arb::storage::rules,
//! t533_common.
//! Моков нет: решения — код ядра на настройках теста.

mod t533_common;

use serde_json::json;

use arb::core::Core;
use arb::core::chain_run;
use arb::core::risk::Mode;
use arb::core::rules_apply;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::rules::{Rule, RuleAction, RuleScope};
use arb::settings::scope::Scope;
use t533_common::{core, set, v};

const TWO: [(&str, &str, &str); 2] = [("bsc_dex", "bsc", "USDT"), ("base_dex", "base", "USDC")];

/// Ядро с правилом «стоп всё» на отказ ордера, режим «В работе»; у mexc — venue.account_chain = `acc` (если задана).
async fn ready(name: &str, new_base: bool, dex: &[(&str, &str, &str)], acc: Option<&str>) -> Core {
    let core = core(name, new_base, "USDT", &[], dex).await;
    if let Some(c) = acc {
        set(
            &core,
            "venue.account_chain",
            Scope::Venue("mexc".into()),
            json!(c),
        )
        .await;
    }
    let rule = Rule {
        id: 0,
        event: ErrorCode::OrderRejected,
        condition: None,
        action: RuleAction::StopAll,
        scope: RuleScope::All,
        enabled: true,
    };
    arb::storage::rules::create(&core.inner.deps.db, rule, "тест")
        .await
        .unwrap();
    core.inner.risk.lock().unwrap().mode = Mode::Running;
    core
}

/// Ошибка операции на площадке по правилу шлюза.
async fn fail(core: &Core, venue: &str) {
    let e = GatewayError::new(ErrorCode::OrderRejected, Some(v(venue)), "отказ ордера");
    let _ = rules_apply::on_error(core, "Покупка", &v(venue), None, &e, 1).await;
}

/// Общий «Стоп» процесса, стопов сетей нет.
fn stopped_all(core: &Core) {
    let r = core.control();
    assert_eq!(r.mode, Mode::Stopped);
    assert!(
        r.chain_off.is_empty() && r.chain_rule.is_empty(),
        "{:?}",
        r.chain_off
    );
}

#[tokio::test]
async fn cex_with_account_chain_stops_only_its_network_and_lifts() {
    let core = ready("cexstop-538", true, &TWO, Some("base")).await;
    fail(&core, "mexc").await;
    let r = core.control();
    assert_eq!(r.mode, Mode::Running, "BSC торгует");
    let why = &r.chain_off["base"];
    assert!(
        why.contains("правило шлюза") && why.contains("mexc"),
        "{why}"
    );
    assert!(!r.chain_off.contains_key("bsc"));
    assert_eq!(r.chain_rule["base"].0, v("mexc"));
    // «Старт base» — сеть снова торгует (отметку правила снимет автоснятие: стоп сети уже не тот — только отметка).
    chain_run::set(&core, "base", true, "тест").unwrap();
    let r = core.control();
    assert_eq!(r.mode, Mode::Running);
    assert!(r.chain_off.is_empty(), "{:?}", r.chain_off);
    // Повтор ошибки — снова стоп только base; общий «Старт» — все сети и без отметок.
    fail(&core, "mexc").await;
    assert!(core.control().chain_off.contains_key("base"));
    core.set_mode(Mode::Running).await;
    let r = core.control();
    assert_eq!(r.mode, Mode::Running);
    assert!(r.chain_off.is_empty() && r.chain_rule.is_empty());
    // Биржа без привязки (bingx — общая для сетей) в том же процессе — общий «Стоп», как раньше.
    fail(&core, "bingx").await;
    stopped_all(&core);
}

#[tokio::test]
async fn cex_without_account_chain_stops_all() {
    let core = ready("cexstop-538-shared", true, &TWO, None).await;
    fail(&core, "mexc").await;
    stopped_all(&core);
}

#[tokio::test]
async fn cex_account_chain_not_in_process_stops_all() {
    let core = ready("cexstop-538-foreign", true, &TWO, Some("ethereum")).await;
    fail(&core, "mexc").await;
    stopped_all(&core);
}

#[tokio::test]
async fn one_network_process_stops_all() {
    let one = [("base_dex", "base", "USDC")];
    let core = ready("cexstop-538-one", true, &one, Some("base")).await;
    fail(&core, "mexc").await;
    stopped_all(&core);
}

#[tokio::test]
async fn legacy_base_cex_error_stops_all_as_before() {
    let core = ready("cexstop-538-old", false, &TWO, Some("base")).await;
    fail(&core, "mexc").await;
    stopped_all(&core);
}
