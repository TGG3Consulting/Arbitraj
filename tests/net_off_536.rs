//! Файл: tests/net_off_536.rs
//! Что делает: решение 536 (шаг 10 плана сетей) — процесс «BSC + Base» (новая база): (1) выключенная сеть (venue.enabled
//! = нет у base_dex) — её бота нет: сети нет в игре, подписка площадки DEX пустая (адаптер по ней снимает задачи),
//! площадка и биржа только этой сети (venue.account_chain) в фоне не работают, кнопки сети — отказ, стопа по лимиту дня
//! и уведомления нет; BSC работает; включение — без перезапуска; (2) выключение при идущей сделке сети — сделка
//! доводится (решение 517 п. 4): сеть и её биржа держатся до конца сделки, потом гаснут; (3) правило «стоп всё» от
//! ошибки площадки DEX одной сети — стоп только её сети, ошибка биржи — общий «Стоп»; старая база — как раньше.
//! Ядро t533_common (SQLite во временной папке, метка новой базы).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (net_off, chain_play, chain_run, daily_net, feed_hold, ledger, rules_apply), t533_common.
//! Моков нет: решения — код ядра на настройках теста.

mod t533_common;

use rust_decimal::Decimal;
use serde_json::json;

use arb::core::Core;
use arb::core::day_view::PairDay;
use arb::core::deal::{Deal, Step};
use arb::core::risk::Mode;
use arb::core::types::{Asset, ChainId, Direction};
use arb::core::{chain_play, chain_run, daily_net, feed_hold, ledger, net_off, rules_apply};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::rules::{Rule, RuleAction, RuleScope};
use arb::settings::scope::Scope;
use t533_common::{core, set, v};

const TWO: [(&str, &str, &str); 2] = [("bsc_dex", "bsc", "USDT"), ("base_dex", "base", "USDC")];

fn net(c: &str) -> ChainId {
    ChainId(c.into())
}

/// Выключатель сети: venue.enabled площадки DEX сети.
async fn switch(core: &Core, dex: &str, on: bool) {
    set(core, "venue.enabled", Scope::Venue(dex.into()), json!(on)).await;
}

/// Режим «В работе».
fn running(core: &Core) {
    core.inner.risk.lock().unwrap().mode = Mode::Running;
}

#[tokio::test]
async fn off_network_has_no_bot_and_other_network_runs() {
    let core = core("net-off-536", true, "USDT", &[], &TWO).await;
    set(
        &core,
        "venue.account_chain",
        Scope::Venue("mexc".into()),
        json!("base"),
    )
    .await;
    running(&core);
    switch(&core, "base_dex", false).await;
    assert!(net_off::off(&core, &net("base")) && !net_off::off(&core, &net("bsc")));
    // Сети нет в игре, подписка площадки DEX пустая (адаптер по пустому списку снимает задачи и соединения).
    assert_eq!(chain_play::active_dexes(&core), vec![v("bsc_dex")]);
    assert!(feed_hold::want_disabled(&core, &v("base_dex")).0.0.is_empty());
    assert!(!net_off::live(&core, &v("base_dex")) && net_off::live(&core, &v("bsc_dex")));
    // Биржа только сети base — в фоне не работает; биржа без привязки — общая, работает.
    assert!(!net_off::live(&core, &v("mexc")) && net_off::live(&core, &v("bingx")));
    // Плашка: base выключена, bsc в работе.
    let rows = core.control().chains;
    let base = rows.iter().find(|r| r.id == "base").unwrap();
    let bsc = rows.iter().find(|r| r.id == "bsc").unwrap();
    assert!(base.off && !base.running, "{base:?}");
    assert!(base.why.as_deref().unwrap().contains("сеть выключена"));
    assert!(!bsc.off && bsc.running, "{bsc:?}");
    // Кнопки сети: выключенная — отказ; включена одна — общими «Старт» / «Стоп».
    let e = chain_run::set(&core, "base", true, "тест").unwrap_err();
    assert!(e.contains("сеть выключена"), "{e}");
    let e = chain_run::set(&core, "bsc", false, "тест").unwrap_err();
    assert!(e.contains("включена одна сеть"), "{e}");
    // Лимит дня: base выключена — стопа и уведомления нет; bsc — стоп только bsc.
    set(&core, daily_net::SETTING, Scope::Global, json!("20")).await;
    {
        let mut r = core.inner.risk.lock().unwrap();
        let pair = PairDay {
            final_usd: Decimal::from(-30),
            result_usd: Decimal::from(-30),
            ..PairDay::default()
        };
        r.day.pairs.insert("bingx:cex_dex@bsc".into(), pair.clone());
        r.day.pairs.insert("bingx:cex_dex@base".into(), pair);
    }
    let (stops, _) = daily_net::check(&core);
    let ids: Vec<&str> = stops.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(ids, vec!["bsc"]);
    let day = core.control().day;
    assert!(
        day.nets["base"]
            .stopped
            .as_deref()
            .unwrap()
            .contains("сеть выключена")
    );
    // Включение — без перезапуска: сеть снова в игре, биржа сети работает.
    switch(&core, "base_dex", true).await;
    assert!(!net_off::off(&core, &net("base")));
    assert!(chain_play::active_dexes(&core).contains(&v("base_dex")));
    assert!(net_off::live(&core, &v("mexc")));
    assert!(!core.control().chains.iter().any(|r| r.off));
}

/// Идущая сделка bingx → base_dex монеты сети base.
fn deal() -> Deal {
    let dir = Direction {
        asset: Asset {
            chain: Some(net("base")),
            ticker: "SKATE".into(),
            contract: None,
        },
        buy_on: v("bingx"),
        sell_on: v("base_dex"),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    Deal::new("536-open".into(), dir, json!({}), Decimal::ZERO)
}

#[tokio::test]
async fn off_with_open_deal_finishes_it_then_network_goes() {
    let core = core("net-off-536-deal", true, "USDT", &[], &TWO).await;
    set(
        &core,
        "venue.account_chain",
        Scope::Venue("mexc".into()),
        json!("base"),
    )
    .await;
    let mut d = deal();
    ledger::save(&core, &d).await;
    switch(&core, "base_dex", false).await;
    // Решение 517 п. 4: выключение не бросает сделку — сеть, поток площадки и биржа сети живут до её конца.
    assert!(net_off::off(&core, &net("base")));
    assert!(chain_play::active_dexes(&core).contains(&v("base_dex")));
    let ((assets, _), held) = feed_hold::want_disabled(&core, &v("base_dex"));
    assert!(held && assets.iter().any(|a| *a.asset() == d.direction.asset));
    assert!(net_off::live(&core, &v("mexc")));
    // Сделка закрыта — сеть гаснет: подписка пустая, биржа сети не работает.
    d.step = Step::Closed;
    ledger::save(&core, &d).await;
    assert_eq!(chain_play::active_dexes(&core), vec![v("bsc_dex")]);
    assert!(feed_hold::want_disabled(&core, &v("base_dex")).0.0.is_empty());
    assert!(!net_off::live(&core, &v("mexc")));
}

/// Правило «стоп всё» на отказ ордера.
async fn stop_all_rule(core: &Core) {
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
}

/// Ошибка операции на площадке по правилу шлюза.
async fn fail(core: &Core, venue: &str) {
    let e = GatewayError::new(ErrorCode::OrderRejected, Some(v(venue)), "отказ ордера");
    let _ = rules_apply::on_error(core, "Покупка", &v(venue), None, &e, 1).await;
}

#[tokio::test]
async fn dex_error_stops_only_its_network_cex_error_stops_all() {
    let core = core("net-off-536-rule", true, "USDT", &[], &TWO).await;
    stop_all_rule(&core).await;
    running(&core);
    fail(&core, "base_dex").await;
    let r = core.control();
    assert_eq!(r.mode, Mode::Running, "другие сети торгуют");
    assert!(
        r.chain_off["base"].contains("правило шлюза"),
        "{:?}",
        r.chain_off
    );
    assert!(!r.chain_off.contains_key("bsc"));
    assert_eq!(r.chain_rule["base"].0, v("base_dex"));
    // Ошибка биржи (аккаунт общий для сетей) — общий «стоп всё», как раньше.
    fail(&core, "bingx").await;
    assert_eq!(core.control().mode, Mode::Stopped);
    // Общий «Старт» — все сети и без отметок стопа по правилу.
    core.set_mode(Mode::Running).await;
    let r = core.control();
    assert!(r.chain_off.is_empty() && r.chain_rule.is_empty());
}

#[tokio::test]
async fn legacy_base_dex_error_stops_all_as_before() {
    let core = core("net-off-536-rule-old", false, "USDT", &[], &TWO).await;
    stop_all_rule(&core).await;
    running(&core);
    switch(&core, "base_dex", false).await;
    // Старая база: выключенная сеть на плашке не помечается (как раньше), ошибка DEX — общий «Стоп».
    assert!(!net_off::off(&core, &net("base")));
    assert!(core.control().chains.iter().all(|r| !r.off));
    fail(&core, "bsc_dex").await;
    let r = core.control();
    assert_eq!(r.mode, Mode::Stopped);
    assert!(r.chain_off.is_empty() && r.chain_rule.is_empty());
}
