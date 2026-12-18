//! Файл: tests/dexdex_universe_ready.rs
//! Что делает: суд С-7-1 (Б1 review-7, этап 7 DEX ↔ DEX) — «вселенная готова считать» (universe_ready.rs) на записанных
//! данных: пулы tests/data/routes_2026-10-29 (route_common), настоящий владелец фонового графа вселенной
//! (pools/graph_owner.rs ensure), dex.graph_background = да — как на живом BSC после выкладки службы вселенной:
//! (1) служба вселенной идёт, фоновый граф запущен, а dex_dex.enum_max_branches / enum_max_ms / money.max_per_trade_usd не
//!     заданы — путь вселенной НЕ включается: котировка циклов прежняя (рыночный реестр, peer = None), причина названа;
//! (2) задана только часть — по-прежнему прежний путь, причина — следующая недостающая настройка;
//! (3) заданы все — путь вселенной (реестр вселенной с peer = рыночный реестр);
//! (4) запись в журнал — только на переходе «готова / не готова» (повтор того же решения — без записи).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, universe_link, universe_ready, pools::{graph,
//! graph_owner}}.

mod route_common;

use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{graph, graph_owner};
use arb::venues::bsc_dex::universe_link::live;
use arb::venues::bsc_dex::universe_ready::{changed, why_not};
use route_common::*;

/// Задать настройку площадки. Ошибок нет (паника теста — не записалась).
async fn set(p: &Parts, n: &str, v: serde_json::Value) {
    p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
}

/// Котировка циклов прежняя (рыночный реестр) или по вселенной (реестр вселенной с peer). Ошибок нет.
fn on_universe(p: &Parts) -> bool {
    p.cycle_quoting().reg.peer().is_some()
}

#[tokio::test]
async fn universe_path_only_when_ready_to_count() {
    let p = parts().await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let u = p.universe();
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    graph_owner::ensure(&p.ctx, &u.reg, &u.tokens, tx);
    set(&p, "dex.graph_background", json!(true)).await;
    assert!(u.reg.graph_cache().bg().started(), "владелец графа вселенной не запущен");
    // (1) ничего не задано — прежний путь, причина названа.
    let why = why_not(&p.ctx, &u).expect("без пределов перебора вселенная не должна быть готова");
    assert!(why.contains("dex_dex.enum_max_branches"), "{why}");
    assert!(!live(&p.ctx, &u) && !on_universe(&p), "служба идёт без enum_* — путь вселенной включился, сигналы пропали бы");
    // (2) часть — прежний путь, причина — следующая недостающая.
    set(&p, "dex_dex.enum_max_branches", json!(100_000)).await;
    set(&p, "dex_dex.enum_max_ms", json!(60_000)).await;
    let why = why_not(&p.ctx, &u).expect("без money.max_per_trade_usd вселенная не должна быть готова");
    assert!(why.contains("money.max_per_trade_usd"), "{why}");
    assert!(!live(&p.ctx, &u) && !on_universe(&p), "без верха входа — путь вселенной включился");
    // (3) всё задано — путь вселенной.
    set(&p, "money.max_per_trade_usd", json!(100)).await;
    assert_eq!(why_not(&p.ctx, &u), None, "якорь (venue.quote_asset = USDT записи) и настройки есть, а не готова");
    assert!(live(&p.ctx, &u) && on_universe(&p), "вселенная готова и фоновый граф идёт, а путь прежний");
    // Снять предел — снова прежний путь (сигналы не пропадают и на обратном шаге).
    p.ctx.settings.set("dex_dex.enum_max_ms", Scope::Venue("bsc_dex".into()), None, "тест").await.unwrap();
    assert!(!live(&p.ctx, &u) && !on_universe(&p), "предел снят — путь вселенной остался");
    // (4) переходы: первое решение и смена — запись; повтор — без записи.
    let v = "dexdex_universe_ready_test";
    assert!(changed(v, false), "первое решение — запись");
    assert!(!changed(v, false), "повтор «не готова» — без записи");
    assert!(changed(v, true), "переход в «готова» — запись");
    assert!(!changed(v, true), "повтор «готова» — без записи");
    assert!(changed(v, false), "переход в «не готова» — запись");
}
