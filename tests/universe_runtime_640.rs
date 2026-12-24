//! Файл: tests/universe_runtime_640.rs
//! Что делает: решение 640-а — служба вселенной в своей среде tokio (venues/bsc_dex/uni_runtime.rs). Проверяет:
//! - служба и её сеанс живут на потоках вселенной: заняты все её потоки — основная среда отвечает в срок, а служба стоит;
//! - остановка и перезапуск службы (dex_dex.enabled) в той же среде: задачи прежнего сеанса погашены, новый работает;
//! - выход: основная среда уничтожается, не дожидаясь занятой среды вселенной;
//! - зависшее чтение службы (время блока, цена газа) не держит такое же чтение сделки, память у них общая;
//! - Ethereum: зависшая сверка сети узла (eth_chainId) у службы не держит чтение сделки.
//!
//! Рыночный реестр — запись routes_2026-10-29 (tests/route_common), адрес Multicall3 — из записи вызовов узла BSC.
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_runtime_common}, arb::venues::bsc_dex. Настройки: числа сцены.

mod route_common;
mod universe_runtime_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};

use arb::gateway::contract::Venue;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::{BscDex, uni_runtime};
use universe_runtime_common::{THREADS, global, node, occupy, recorded_multicall, set, until};

async fn life() -> Arc<AtomicBool> {
    let p = route_common::parts().await;
    global(&p, &[("cpu.threads_max", json!(2)), (uni_runtime::THREADS, json!(THREADS))]).await;
    set(&p, &[
        ("dex_dex.enabled", json!(true)), ("dex_dex.universe_rps", json!(100)), ("dex_dex.universe_batch", json!(50)),
        ("dex_dex.follow_wait_max_ms", json!(1500)), ("dex.verify_retry_s", json!(1)), ("dex.multicall3", json!(recorded_multicall())),
    ]).await;
    let (tx, _rx) = mpsc::channel(64);
    p.market_link.publish(&p.pools(tx));
    let (v, u) = (BscDex::of(p.clone()), p.universe());
    let on = || u.running.load(Ordering::Acquire);
    assert!(v.dex_universe(Arc::new(Notify::new())).await.is_ok());
    until("сеанс начат", on).await;
    let own = uni_runtime::handle().expect("среда вселенной создана");
    assert!(own.id() != Handle::current().id() && !uni_runtime::here());
    let name = || std::thread::current().name().map(str::to_string);
    let work = own.spawn(async move { name() }).await.unwrap();
    let calc = own.spawn_blocking(name).await.unwrap();
    assert_eq!((work.as_deref(), calc.as_deref()), (Some("arb-universe"), Some("arb-uni-calc")));

    // Все потоки вселенной заняты: таймеры и настройки основной среды идут, служба настройку не видит — она живёт там.
    let free = occupy(&own).await;
    let from = Instant::now();
    set(&p, &[("dex_dex.enabled", json!(false))]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(from.elapsed() < Duration::from_secs(3), "основная среда ждала вселенную: {:?}", from.elapsed());
    let pass = tokio::time::timeout(Duration::from_secs(2), u.scan.lock()).await;
    assert!(pass.is_ok(), "проход кругов ждёт службу");
    drop(pass);
    assert!(on(), "служба остановилась — она не на потоках вселенной");
    let old = u.session.lock().unwrap().clone();
    assert!(!old.is_empty());
    free.store(true, Ordering::SeqCst);

    // Остановка гасит сеанс; включили снова — новый сеанс в той же среде.
    until("служба остановлена", || !on() && old.iter().all(|t| t.is_finished())).await;
    set(&p, &[("dex_dex.enabled", json!(true))]).await;
    until("служба поднята снова", on).await;
    assert_eq!(uni_runtime::handle().map(|h| h.id()), Some(own.id()));
    occupy(&own).await
}

#[test]
fn the_service_lives_and_dies_on_its_own_threads() {
    let main = tokio::runtime::Builder::new_multi_thread().worker_threads(THREADS).enable_all().build().unwrap();
    let free = main.block_on(life());
    // Выход процесса: занятую среду вселенной никто не ждёт.
    let from = Instant::now();
    drop(main);
    assert!(from.elapsed() < Duration::from_secs(5), "{:?}", from.elapsed());
    free.store(true, Ordering::SeqCst);
}

/// Сроки HTTP (длиннее ожиданий теста) и число потоков вселенной.
async fn limits(p: &Parts) {
    global(p, &["http.timeout_ms", "http.body_idle_ms", "http.total_ms", "http.max_body_bytes"].map(|n| (n, json!(60_000)))).await;
    global(p, &[(uni_runtime::THREADS, json!(THREADS))]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_read_of_the_service_does_not_hold_the_trade() {
    let p = Parts::new(route_common::ctx().await);
    let (url, stuck) = node(&["eth_getBlockByNumber", "eth_gasPrice"]).await;
    limits(&p).await;
    set(&p, &[
        ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(1000)), ("dex_dex.universe_rps", json!(1000)),
        ("feed.stale_after_ms", json!(600_000)), ("feed.max_block_age_ms", json!(600_000)),
        ("dex.gas_mode", json!("legacy")), ("send.gas_price_markup_pct", json!("0")),
    ]).await;
    // Голова 100 со временем: без него цену газа со своего узла (петля) не читают вовсе (node/head_age.rs check).
    p.heads.observe(100);
    let ms = u64::try_from(Utc::now().timestamp_millis()).unwrap();
    p.heads.remember_time(100, BlockTime { secs: ms / 1000, millis: ms });
    let (rt, own) = uni_runtime::enter(&p).unwrap().expect("настройка задана");
    let o = own.clone();
    let mut time = rt.spawn(async move { o.heads.time_since(&o.ctx, 101).await.map_err(|e| e.message) });
    let o = own.clone();
    let mut gas = rt.spawn(async move { o.gas.wei(&o.ctx, &o.heads).await.map_err(|e| e.message) });
    tokio::select! {
        () = until("чтения службы зависли", || stuck.lock().unwrap().len() == 2) => {}
        r = &mut time => panic!("чтение времени не зависло: {r:?}"),
        r = &mut gas => panic!("чтение цены газа не зависло: {r:?}"),
    }

    let wait = Duration::from_secs(10);
    let at = tokio::time::timeout(wait, p.heads.time_since(&p.ctx, 101)).await.expect("время блока ждёт службу").unwrap();
    assert_eq!(at.0, 101);
    let price = tokio::time::timeout(wait, p.gas.wei(&p.ctx, &p.heads)).await.expect("цена газа ждёт службу").unwrap();
    assert_eq!(price.to::<u64>(), 1_000_000_000);
    assert_eq!((own.heads.block_time(), own.gas.known().map(|g| g.0)), (Some(at), Some(100)), "память чтений общая");
    assert!(!time.is_finished() && !gas.is_finished());
}

/// Ethereum: сеть узла сверяют до первого чтения (у BSC с моделью legacy — нет). Чтение времени блока у службы и у сделки под своими
/// замками, общей могла бы быть только сверка.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_chain_check_of_the_service_does_not_hold_the_trade() {
    let p = Parts::new(route_common::ctx().await.for_place("eth_dex"));
    let (url, stuck) = node(&["eth_chainId"]).await;
    limits(&p).await;
    set(&p, &[
        ("dex.chain", json!("ethereum")), ("dex.evm_chain_id", json!(1)), ("dex.gas_mode", json!("ethereum_eip1559")),
        ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(1000)),
    ]).await;
    let (rt, own) = uni_runtime::enter(&p).unwrap().expect("настройка задана");
    let mut time = rt.spawn(async move { own.heads.time_since(&own.ctx, 101).await.map_err(|e| e.message) });
    tokio::select! {
        () = until("сверка сети у службы зависла", || stuck.lock().unwrap().contains("eth_chainId")) => {}
        r = &mut time => panic!("сверка сети у службы не зависла: {r:?}"),
    }
    let at = tokio::time::timeout(Duration::from_secs(10), p.heads.time_since(&p.ctx, 101)).await;
    assert_eq!(at.expect("сделка ждёт сверку сети службы").unwrap().0, 101);
    assert!(!time.is_finished());
    time.abort();
}

/// Настройки нет — своей среды у службы нет, всё как раньше.
#[tokio::test]
async fn without_the_setting_nothing_changes() {
    let p = Parts::new(route_common::ctx().await);
    assert!(uni_runtime::enter(&p).unwrap().is_none());
}
