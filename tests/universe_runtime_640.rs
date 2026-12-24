//! Файл: tests/universe_runtime_640.rs
//! Что делает: решение 640-а — служба вселенной в своей среде tokio (venues/bsc_dex/uni_runtime.rs). Проверяет:
//! - служба и её сеанс живут на потоках вселенной: заняты все её потоки — основная среда отвечает в срок, а служба стоит;
//! - остановка и перезапуск службы (dex_dex.enabled) в той же среде: задачи прежнего сеанса погашены, новый работает;
//! - выход: основная среда уничтожается, не дожидаясь занятой среды вселенной;
//! - зависшее чтение службы (время блока, цена газа) не держит такое же чтение сделки, память у них общая.
//!
//! Рыночный реестр — запись routes_2026-10-29 (tests/route_common), адрес Multicall3 — из записи вызовов узла BSC.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, axum, arb::venues::bsc_dex. Настройки: числа сцены.

mod route_common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{Json, Router, routing::post};
use chrono::Utc;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};

use arb::gateway::contract::Venue;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::{BscDex, uni_runtime};

const THREADS: usize = 2;

/// Адрес Multicall3 из записи: цель вызова aggregate3. Паника — записи нет.
fn recorded_multicall() -> String {
    let text = std::fs::read_to_string("tests/data/node_calls_2026-10-24.json").unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let is = |c: &&Value| c["name"].as_str().unwrap().contains("aggregate3");
    let call = v["calls"].as_array().unwrap().iter().find(is).unwrap();
    call["params"][0]["to"].as_str().unwrap().to_string()
}

async fn set(p: &Parts, rows: &[(&str, Value)]) {
    for (n, v) in rows {
        let at = Scope::Venue("bsc_dex".into());
        p.ctx.settings.set(n, at, Some(v.clone()), "тест").await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
}

async fn global(p: &Parts, rows: &[(&str, Value)]) {
    for (n, v) in rows {
        p.ctx.settings.set(n, Scope::Global, Some(v.clone()), "тест").await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
}

/// Ждать условия до 10 с. Паника — не дождались.
async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..1000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались за 10 с: {what}");
}

/// Занимает все потоки вселенной, пока не отпустят. Возвращает: «отпустить».
async fn occupy(own: &Handle) -> Arc<AtomicBool> {
    let (free, busy) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    for _ in 0..THREADS {
        let (free, busy) = (free.clone(), busy.clone());
        own.spawn(async move {
            busy.fetch_add(1, Ordering::SeqCst);
            while !free.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    }
    until("потоки вселенной заняты", || busy.load(Ordering::SeqCst) == THREADS).await;
    free
}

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

/// Узел, который первый запрос каждого метода из `hang` не отвечает никогда. Возвращает: адрес, что уже зависло.
async fn node(hang: [&'static str; 2]) -> (String, Arc<Mutex<HashSet<String>>>) {
    let seen: Arc<Mutex<HashSet<String>>> = Default::default();
    let known = seen.clone();
    let reply = move |Json(b): Json<Value>| {
        let m = b["method"].as_str().unwrap_or_default().to_string();
        let stuck = hang.contains(&m.as_str()) && known.lock().unwrap().insert(m.clone());
        async move {
            if stuck {
                std::future::pending::<()>().await;
            }
            let r = match m.as_str() {
                "eth_gasPrice" => json!("0x3b9aca00"),
                "eth_getBlockByNumber" => json!({"hash": format!("{:#066x}", 1), "timestamp": format!("{:#x}", Utc::now().timestamp())}),
                _ => Value::Null,
            };
            Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": r}))
        }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    (url, seen)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_read_of_the_service_does_not_hold_the_trade() {
    let p = Parts::new(route_common::ctx().await);
    let (url, stuck) = node(["eth_getBlockByNumber", "eth_gasPrice"]).await;
    global(&p, &["http.timeout_ms", "http.body_idle_ms", "http.total_ms", "http.max_body_bytes"].map(|n| (n, json!(60_000)))).await;
    global(&p, &[(uni_runtime::THREADS, json!(THREADS))]).await;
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
    time.abort();
    gas.abort();
}

/// Настройки нет — своей среды у службы нет, всё как раньше.
#[tokio::test]
async fn without_the_setting_nothing_changes() {
    let p = Parts::new(route_common::ctx().await);
    assert!(uni_runtime::enter(&p).unwrap().is_none());
}
