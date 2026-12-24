//! Файл: tests/universe_620_tasks.rs
//! Что делает: решение 620 (К26: С4-3, С4-4) — задачи вселенной не остаются сиротами, на записанных пулах routes_2026-10-29
//! (tests/route_common; логи — receipts_2026-10-25):
//! 1. пересыльщик подписки (pools/created.rs, fee_watch.rs, wallet/events.rs — LogRx::forward отдельной задачей без ручки)
//!    кончается сам, когда снято «соединение» сессии; то же — когда ушёл получатель;
//! 2. задача пачки слушателей (attach.rs → Sink.tasks) гасится сбросом сеанса (universe_session.rs Session);
//! 3. сеанс со своей головой и лентой (режим П, связи с рынком нет): задач больше, чем у сеанса на общей голове; остановка
//!    гасит все;
//! 4. решение 640-6: новый сеанс не начинается, пока прежний не сброшен; когда замок свободен, признаки прежнего уже сняты.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, receipts_common}, arb::venues::bsc_dex::{node::receipts, pools::{attach, universe_*}}. Моков нет.

mod receipts_common;
mod route_common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::Address;
use serde_json::json;
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::receipts::Feed;
use arb::venues::bsc_dex::node::receipts_chain::logs_of;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::created::Watch;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::universe_attach::Sink;
use arb::venues::bsc_dex::pools::universe_session::{self, Session};
use arb::venues::bsc_dex::pools::{attach, universe_live};
use arb::venues::bsc_dex::resubscribe::place::Mode;
use receipts_common::{load, result};
use route_common::{CAKE, CAKE_USDT_PCS, USDT};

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

#[tokio::test]
async fn a_forwarder_ends_with_its_connection_or_receiver() {
    let feed = Feed::default();
    // Соединение снято (конец сессии, отмена задачи сеанса) — лента сняла подписку, пересыльщик вышел.
    let conn = feed.open_idle();
    let sub = conn.subscribe(&json!(["logs", {}])).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let fwd = tokio::spawn(sub.rx.forward(move |raw| tx.send(raw.get().to_string()).is_ok()));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!fwd.is_finished(), "подписка жива — пересыльщик работает");
    drop(conn);
    until("пересыльщик вышел с соединением", || fwd.is_finished()).await;
    assert!(rx.recv().await.is_none(), "канал сессии закрыт");
    // Получатель ушёл, соединение живо — пересыльщик выходит на первом же логе.
    let conn = feed.open_idle();
    let sub = conn.subscribe(&json!(["logs", {}])).unwrap();
    let (tx, rx) = mpsc::unbounded_channel::<String>();
    let fwd = tokio::spawn(sub.rx.forward(move |raw| tx.send(raw.get().to_string()).is_ok()));
    drop(rx);
    let rec = load("responses.json");
    let n = rec["window"][1].as_u64().unwrap();
    let logs = logs_of(result(&rec, &format!("receipts {n}")).as_array().unwrap());
    assert!(!logs.is_empty(), "в записи блока нет логов");
    feed.deliver(&logs, n);
    until("пересыльщик вышел без получателя", || fwd.is_finished()).await;
    drop(conn);
}

#[tokio::test]
async fn listener_batches_are_aborted_with_the_session() {
    let p = route_common::parts().await;
    let own = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set("dex.pools_per_sub", own, Some(json!(10)), "тест").await.unwrap();
    let (out, _events) = mpsc::channel(64);
    let pools = p.pools(out);
    let (u, sink) = (p.universe(), Sink::default());
    let session = Session::new(u, sink.tasks.clone());
    let e = p.registry.get(&PoolRef::Contract(CAKE_USDT_PCS)).unwrap();
    let found = Found {
        family: e.family,
        reference: e.pool.reference.clone(),
        token0: e.pool.token0,
        token1: e.pool.token1,
        coin: CAKE,
        fee_pips: e.pool.fee_pips,
        tick_spacing: e.pool.tick_spacing,
        bin_step: None,
        key: None,
        hooks: None,
    };
    let watch = Watch {
        coins: HashMap::from([(CAKE, "CAKE".to_string())]),
        usdt: USDT,
        scanned: sink.scanned.clone(),
        known: sink.known.clone(),
        tasks: sink.tasks.clone(),
        late: sink.late.clone(),
    };
    assert_eq!(attach::attach(&pools, &watch, vec![found], false).await.unwrap(), 1);
    let batch: Vec<AbortHandle> = sink.tasks.lock().unwrap().iter().map(|t| t.abort_handle()).collect();
    assert_eq!(batch.len(), 1, "пачка слушателей — одна задача");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!batch[0].is_finished(), "слушатель пачки работает");
    drop(session);
    until("задача пачки погашена", || batch.iter().all(AbortHandle::is_finished)).await;
    assert!(sink.tasks.lock().unwrap().is_empty());
}

/// Сеанс вселенной: старт, число задач, остановка как у службы — все погашены. Возвращает: (своя ли голова, задач).
async fn session_tasks(p: &Parts) -> (bool, usize) {
    let u = p.universe();
    let (tx, rx) = mpsc::channel(16);
    let found: universe_live::Found = Arc::new(tokio::sync::Mutex::new(rx));
    let kick = Arc::new(Notify::new());
    let live = tokio::spawn(universe_live::run(p.clone(), u.clone(), kick, (found, tx), Address::ZERO, 100));
    until("сеанс начат", || u.running.load(Ordering::Acquire)).await;
    let own = u.own.load(Ordering::Acquire);
    let tasks: Vec<AbortHandle> = u.session.lock().unwrap().clone();
    live.abort();
    assert!(live.await.unwrap_err().is_cancelled());
    universe_session::stopped(&u, "служба вселенной остановлена");
    until("задачи сеанса погашены", || tasks.iter().all(AbortHandle::is_finished)).await;
    (own, tasks.len())
}

#[tokio::test]
async fn a_session_with_its_own_head_stops_every_task() {
    let shared = route_common::parts().await;
    let (mtx, _mrx) = mpsc::channel(64);
    let market = shared.pools(mtx);
    shared.market_link.publish(&market);
    let (own, base) = session_tasks(&shared).await;
    assert!(!own, "связь с рынком есть — голова общая");
    let alone = route_common::parts().await;
    alone.place.set(Mode::P);
    let (own, tasks) = session_tasks(&alone).await;
    assert!(own, "режим П без рынка — своя голова");
    assert_eq!(tasks, base + 2, "свои голова и прогрев газа — две задачи сверх общих");
}

#[tokio::test]
async fn a_new_session_waits_until_the_old_one_is_dropped() {
    let p = route_common::parts().await;
    let (mtx, _mrx) = mpsc::channel(64);
    p.market_link.publish(&p.pools(mtx));
    let u = p.universe();
    let on = || u.running.load(Ordering::Acquire);
    // Прежний сеанс ещё сбрасывается: его замок занят.
    let old = u.alive.clone().lock_owned().await;
    let (tx, rx) = mpsc::channel(16);
    let found: universe_live::Found = Arc::new(tokio::sync::Mutex::new(rx));
    let live = tokio::spawn(universe_live::run(p.clone(), u.clone(), Arc::new(Notify::new()), (found, tx), Address::ZERO, 100));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!on(), "новый сеанс начат раньше сброса прежнего");
    drop(old);
    until("новый сеанс начат", on).await;
    // Сеанс отменён: замок свободен только после сброса признаков.
    let next = u.alive.clone();
    let seen = tokio::spawn(async move {
        let _one = next.lock_owned().await;
        u.running.load(Ordering::Acquire)
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!seen.is_finished(), "сеанс работает, а замок свободен");
    live.abort();
    assert!(!seen.await.unwrap(), "замок отдан раньше сброса признаков");
}
