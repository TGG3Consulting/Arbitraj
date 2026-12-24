//! Файл: tests/universe_runtime_late_640.rs
//! Что делает: решение 640-а — число потоков dex_dex.runtime_threads задают после запуска процесса (pools/universe.rs run, disabled;
//! uni_runtime.rs enter). Проверяет:
//! - служба ещё не поднята: число задали, направление включили — служба поднялась в своей среде, раньше среды нет;
//! - служба ждёт рынок (до «Старт»): число задали — она сама поднялась заново в своей среде;
//! - сеанс идёт в основной среде: число его не прерывает; выключили и включили — следующий в своей; другое число среду не меняет.
//! - число записали посреди подъёма (среда выбрана, слежение ещё не началось) — не потеряно;
//! - паника подъёма в любой среде — причина и «кончилась сама», служба идёт дальше (pools/universe_rise.rs apart).
//!
//! Где служба живёт, видно по занятым потокам: заняты все потоки вселенной — выключение направления она не видит.
//! Среда одна на процесс, поэтому сцены идут подряд в одном тесте, а файл — отдельный от universe_runtime_640.rs.
//! Рыночный реестр — запись routes_2026-10-29 (tests/route_common), адрес Multicall3 — из записи вызовов узла BSC.
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_runtime_common}, arb::venues::bsc_dex. Настройки: числа сцены.

mod route_common;
mod universe_runtime_common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;

use arb::gateway::contract::Venue;
use arb::gateway::errors::GatewayResult;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_rise::apart;
use arb::venues::bsc_dex::{BscDex, uni_runtime};
use universe_runtime_common::{THREADS, global, occupy, recorded_multicall, set, until};

async fn enabled(p: &Parts, on: bool) {
    set(p, &[("dex_dex.enabled", json!(on))]).await;
}

async fn threads(p: &Parts, n: usize) {
    global(p, &[(uni_runtime::THREADS, json!(n))]).await;
}

/// Площадка с настройками службы, без dex_dex.runtime_threads, и служба, запущенная ядром. `market` — есть ли подписка на рынок.
async fn started(on: bool, market: bool) -> (Parts, BscDex) {
    let p = route_common::parts().await;
    global(&p, &[("cpu.threads_max", json!(2))]).await;
    set(&p, &[
        ("dex_dex.universe_rps", json!(100)), ("dex_dex.universe_batch", json!(50)), ("dex_dex.follow_wait_max_ms", json!(1500)),
        ("dex.verify_retry_s", json!(1)), ("dex.multicall3", json!(recorded_multicall())),
    ]).await;
    enabled(&p, on).await;
    if market {
        link(&p);
    }
    let v = BscDex::of(p.clone());
    assert!(v.dex_universe(Arc::new(Notify::new())).await.is_ok());
    (p, v)
}

/// «Старт» сети: подписка на рынок появилась.
fn link(p: &Parts) {
    let (tx, _rx) = mpsc::channel(64);
    p.market_link.publish(&p.pools(tx));
}

fn running(p: &Parts) -> bool {
    p.universe().running.load(Ordering::Acquire)
}

fn says(p: &Parts, what: &str) -> bool {
    p.universe().status().reason.is_some_and(|r| r.contains(what))
}

/// Подъём, который падает.
async fn falls() -> (GatewayResult<()>, bool) {
    panic!("подъём упал")
}

/// Живёт ли служба на потоках вселенной: занимает их все и выключает направление. Служба после этого остановлена.
async fn lives_there(p: &Parts, own: &Handle) -> bool {
    until("сеанс начат", || running(p)).await;
    let free = occupy(own).await;
    enabled(p, false).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let there = running(p);
    free.store(true, Ordering::SeqCst);
    until("служба остановлена", || !running(p) && says(p, "направление выключено")).await;
    there
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_number_of_threads_is_set_after_the_process_has_started() {
    // Служба не поднята: направление выключено. Числа одного мало — среда появляется с подъёмом.
    let (p, _v) = started(false, true).await;
    until("служба ждёт настройку", || says(&p, "направление выключено")).await;
    threads(&p, THREADS).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(uni_runtime::handle().is_none() && !running(&p));
    enabled(&p, true).await;
    until("среда создана подъёмом", || uni_runtime::handle().is_some()).await;
    let own = uni_runtime::handle().unwrap();
    assert!(lives_there(&p, &own).await, "служба поднялась в основной среде");

    // До «Старт»: служба поднята вместе с ботом и ждёт рынок. Число задали — «Старт» застаёт её уже в своей среде.
    let (p, _v) = started(true, false).await;
    until("служба ждёт рынок", || says(&p, "ждём подписку")).await;
    threads(&p, THREADS).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    link(&p);
    assert!(lives_there(&p, &own).await, "служба осталась в основной среде");

    // Подъём стоит на очереди хода: среда уже выбрана, за настройками ещё никто не следит.
    let (p, _v) = started(false, false).await;
    until("служба ждёт настройку", || says(&p, "направление выключено")).await;
    let turn = p.universe().turn.clone();
    let held = turn.lock().await;
    enabled(&p, true).await;
    until("подъём начат", || p.universe().status().reason.is_none()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    threads(&p, THREADS).await;
    drop(held);
    tokio::time::sleep(Duration::from_millis(500)).await;
    link(&p);
    assert!(lives_there(&p, &own).await, "число, записанное посреди подъёма, потеряно");

    // Паника подъёма — итог, а не конец службы: дальше пауза и новый подъём (tests/universe_620_restart.rs).
    let u = p.universe();
    for rt in [Handle::current(), own.clone()] {
        u.running.store(true, Ordering::Release);
        let (res, fell) = apart(&rt, &p.ctx, &u, falls()).await;
        assert!(fell && !running(&p) && res.unwrap_err().message.contains("подъём упал"));
    }

    // Сеанс идёт в основной: число его не прерывает, следующий подъём — в своей.
    let (p, _v) = started(true, true).await;
    until("сеанс начат", || running(&p)).await;
    let session: Vec<AbortHandle> = p.universe().session.lock().unwrap().clone();
    threads(&p, THREADS).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(running(&p) && !session.is_empty() && session.iter().all(|t| !t.is_finished()), "сеанс прерван");
    assert!(!lives_there(&p, &own).await, "сеанс перенесён на ходу");
    threads(&p, THREADS + 1).await;
    enabled(&p, true).await;
    assert!(lives_there(&p, &own).await, "следующий подъём — не в своей среде");
    assert_eq!(uni_runtime::handle().map(|h| h.id()), Some(own.id()));
    assert_eq!(own.metrics().num_workers(), THREADS, "число потоков созданной среды не меняется");
}
