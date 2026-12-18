//! Файл: tests/dexdex_universe_stop.rs
//! Что делает: суд С-8-4 (review-8 «Гипотезы релиза», Г1) — остановка службы вселенной на ходу на записанных данных
//! (рыночный реестр записи routes_2026-10-29, блок 130521896 — tests/route_common): настоящий сеанс слушателей
//! вселенной (pools/universe_live.rs run, связь с рынком опубликована — общая голова и лента) запускается, становится
//! путём циклов (готова, снимок фонового графа опубликован), затем отменяется так же, как служба (pools/universe.rs:
//! live.abort() + universe_session::stopped):
//! 1. служба не работает → universe_ready::why_not называет причину, universe_link::live = false — прежний путь;
//!    снимок графа вселенной снят;
//! 2. все задачи сеанса погашены (ручки отмены Universe.session первого сеанса — завершены), сирот нет;
//! 3. повторный старт — ровно один комплект задач (столько же, сколько в первый раз), старые не ожили; вторая остановка
//!    гасит и его.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{universe_link, universe_ready, pools::{graph,
//! universe_live, universe_session}}.

mod route_common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::Address;
use serde_json::json;
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::parts_universe::Universe;
use arb::venues::bsc_dex::pools::{graph, universe_live, universe_session};
use arb::venues::bsc_dex::universe_link::live;
use arb::venues::bsc_dex::universe_ready::why_not;
use route_common::*;

/// Задать настройку площадки. Ошибок нет (паника теста — не записалась).
async fn set(p: &Parts, n: &str, v: serde_json::Value) {
    p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
}

/// Ждать условия до 10 с. Ошибок нет (паника — не дождались).
async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..1000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались за 10 с: {what}");
}

/// Задачи текущего сеанса (копия ручек). Ошибок нет.
fn session(u: &Universe) -> Vec<AbortHandle> {
    u.session.lock().unwrap().clone()
}

#[tokio::test]
async fn stopping_service_returns_old_path_and_leaves_no_session_tasks() {
    let p = parts().await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    for (n, v) in [
        ("dex.graph_background", json!(true)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("money.max_per_trade_usd", json!(100)),
    ] {
        set(&p, n, v).await;
    }
    // Рынок опубликовал связь — сеанс вселенной идёт сразу, на общей голове и ленте.
    let (mtx, _mrx) = mpsc::channel(64);
    let market = p.pools(mtx);
    p.market_link.publish(&market);
    let u = p.universe();
    let (tx, rx) = mpsc::channel(16);
    let found: universe_live::Found = Arc::new(tokio::sync::Mutex::new(rx));
    let kick = Arc::new(Notify::new());
    let start = || {
        let run = universe_live::run(p.clone(), u.clone(), kick.clone(), (found.clone(), tx.clone()), Address::ZERO, 100);
        tokio::spawn(run)
    };
    // Первый старт: служба работает, снимок опубликован — путь вселенной.
    let live1 = start();
    until("сеанс начат", || u.running.load(Ordering::Acquire)).await;
    let s1 = session(&u);
    assert!(!s1.is_empty(), "у сеанса нет задач");
    let bg = u.reg.graph_cache().bg().clone();
    until("снимок графа вселенной", || bg.load().is_some()).await;
    assert_eq!(why_not(&p.ctx, &u), None, "служба работает и снимок есть, а не готова");
    assert!(live(&p.ctx, &u), "служба работает — путь вселенной");
    // Остановка на ходу — как pools/universe.rs.
    live1.abort();
    assert!(live1.await.unwrap_err().is_cancelled());
    universe_session::stopped(&u, "служба вселенной остановлена");
    assert!(!u.running.load(Ordering::Acquire) && session(&u).is_empty());
    assert!(bg.load().is_none(), "снимок графа вселенной не снят");
    let why = why_not(&p.ctx, &u).expect("служба остановлена — вселенная не должна быть готова");
    assert!(why.contains("служба вселенной не работает"), "{why}");
    assert!(!live(&p.ctx, &u), "служба остановлена — путь вселенной остался");
    until("задачи первого сеанса погашены", || s1.iter().all(AbortHandle::is_finished)).await;
    // Повторный старт — ровно один комплект задач; задачи первого сеанса не ожили.
    let live2 = start();
    until("второй сеанс начат", || u.running.load(Ordering::Acquire)).await;
    let s2 = session(&u);
    assert_eq!(s2.len(), s1.len(), "второй комплект задач сеанса — другого размера");
    assert!(s1.iter().all(AbortHandle::is_finished), "задачи первого сеанса ожили");
    live2.abort();
    assert!(live2.await.unwrap_err().is_cancelled());
    universe_session::stopped(&u, "служба вселенной остановлена");
    until("задачи второго сеанса погашены", || s2.iter().all(AbortHandle::is_finished)).await;
    assert!(!live(&p.ctx, &u));
}
