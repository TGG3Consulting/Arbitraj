//! Файл: tests/universe_asleep_669.rs
//! Что проверяет: решение 669 — круг перепроверки спящих пулов вселенной (pools/universe_asleep.rs):
//! - запись Camelot V4 (40 пулов, остатки того же дня): спящие, у которых денег уже не меньше порога, попадают в канал найденного,
//!   остальные — нет; срок не задан или идёт проход волн — ни одного вопроса узлу; круг не короче срока; числа — в состоянии;
//! - запись 6291 пары Uniswap V2: из подключённых спящих перечитать просят только ту, где деньги изменились и их хватает;
//! - место в очереди служб перепроверка получает после всех ждущих, даже пришедших позже.
//!
//! Условное: порог предотбора в сцене меняется, чтобы часть пулов спала; во второй сцене остатки двух пар изменены.
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_npm_common, universe_rate_common}.

mod route_common;
mod universe_npm_common;
mod universe_rate_common;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alloy_primitives::U256;
use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::timeout;

use arb::core::types::{PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::service_pace;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_asleep::{self, EVERY};
use arb::venues::bsc_dex::pools::universe_store::{self as store, SRC_ENUM, UniPool};
use arb::venues::bsc_dex::pools::{universe_import, universe_unrated, universe_wave2::Fails};
use universe_npm_common::{LIMIT, MC, USDC, cfg};

/// Круги перепроверки в задаче. Возвращает: задачу и канал найденного.
fn start(p: &Parts) -> (tokio::task::JoinHandle<()>, mpsc::Receiver<Vec<UniPool>>) {
    let (tx, rx) = mpsc::channel(64);
    let (p, u) = (p.clone(), p.universe());
    let t = tokio::spawn(async move {
        let ctx = p.service_ctx();
        match universe_asleep::run(&p, &ctx, &u, (MC.parse().unwrap(), 10), &tx).await {}
    });
    (t, rx)
}

/// Ждать конца круга до минуты. Паника — срок вышел.
async fn lap(p: &Parts) {
    let end = Instant::now() + LIMIT;
    while p.universe().status().recheck.lap_s.is_none() {
        assert!(Instant::now() < end, "круг не кончился");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn rich_sleepers_are_found_again() {
    let (p, _, asked, _) = universe_npm_common::stand(route_common::ctx().await).await;
    let venue = || Scope::Venue("bsc_dex".into());
    let set = |n: &'static str, v| universe_npm_common::set(&p, n, venue(), v);
    set("dex_dex.universe_rps", json!(100_000)).await;
    set("dex.shallow_pools_per_pair", json!(0)).await;
    let (tx, mut rx) = mpsc::channel(64);
    let mut fails = Fails::default();
    let (ctx, u) = (p.ctx.clone(), p.universe());
    universe_import::run(&ctx, &u, &cfg(), 7, (&tx, &tokio::sync::Notify::new()), &mut fails).await;
    drop(tx);
    let mut all = Vec::new();
    while let Some(part) = rx.recv().await {
        all.extend(part);
    }
    // Порог высокий — почти все спят; у кого из них набирается 1 USD, показывает предотбор.
    u.prices.anchor(USDC.parse().unwrap());
    let size = (MC.parse().unwrap(), 10);
    set("dex.min_pool_liquidity_usd", json!(1_000)).await;
    let was = universe_unrated::rate(&ctx, &u, size, all).await.unwrap();
    let asleep: Vec<UniPool> = was.sleepers.into_iter().chain(was.unpriced).collect();
    set("dex.min_pool_liquidity_usd", json!(1)).await;
    let (mut want, mut rest) = (HashSet::new(), asleep.clone());
    for _ in 0..3 {
        let v = universe_unrated::rate(&ctx, &u, size, rest).await.unwrap();
        want.extend(v.on.iter().map(|x| x.0.key()));
        rest = v.unpriced;
    }
    assert!(!want.is_empty() && want.len() < asleep.len(), "запись не различает: {} из {}", want.len(), asleep.len());
    store::set_sleep(&ctx, &asleep).await.unwrap();

    // Срок не задан — ни одного вопроса.
    asked.store(0, Ordering::SeqCst);
    let (t, mut rx) = start(&p);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0, "срок не задан, а узел спрошен");
    // Идёт проход волн — ждём его.
    let waves = u.turn.lock().await;
    set(EVERY, json!(3)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0, "перепроверка не уступила волнам");
    drop(waves);
    let from = Instant::now();
    lap(&p).await;
    assert!(from.elapsed() >= Duration::from_millis(2_500), "чтения не распределены по сроку: {:?}", from.elapsed());
    let r = u.status().recheck;
    let addresses: HashSet<String> = asleep.iter().map(|x| x.sleep_key()).collect();
    // `read` здесь уже может быть нулём: следующий круг начинается сразу.
    assert_eq!((r.asleep, r.thin, r.lap_read), (addresses.len(), 0, addresses.len()), "{r:?}");
    let mut got = HashSet::new();
    while let Ok(Some(part)) = timeout(Duration::from_millis(200), rx.recv()).await {
        got.extend(part.iter().map(|x| x.key()));
    }
    assert_eq!(got, want, "найдены не те спящие");
    t.abort();
}

#[tokio::test]
async fn only_changed_money_asks_to_reread() {
    let s = universe_rate_common::scene(false).await;
    let usdt = universe_rate_common::USDT;
    // Пары со USDT: две с деньгами и одна любая.
    let money = |e: &arb::venues::bsc_dex::pools::registry::Entry| match e.pool.state {
        PoolState::V2 { reserve0, reserve1 } if e.pool.token0 == usdt => (reserve0, reserve1),
        PoolState::V2 { reserve0, reserve1 } => (reserve1, reserve0),
        _ => panic!("не V2"),
    };
    let list = s.u.reg.snapshot();
    let mut mine: Vec<_> = list.iter().filter(|e| [e.pool.token0, e.pool.token1].contains(&usdt)).collect();
    mine.sort_by_key(|e| std::cmp::Reverse(money(e).0));
    mine.truncate(3);
    assert!(mine.len() == 3 && money(mine[2]).0 > U256::from(1_000_000_000u64), "на записи мало пар с деньгами");
    // Остатки: первая — как в реестре, во вторую пришли деньги, в третьей почти ничего не осталось.
    let (mut book, mut rows, mut refs) = (HashMap::new(), Vec::new(), Vec::new());
    for (n, e) in mine.iter().enumerate() {
        let PoolRef::Contract(pool) = e.pool.reference else { panic!("пара без адреса") };
        let (cash, coin) = money(e);
        let (cash, coin) = [(cash, coin), (cash * U256::from(2), coin), (U256::from(10_000), U256::from(1))][n];
        for t in [e.pool.token0, e.pool.token1] {
            let v = if t == usdt { cash } else { coin };
            book.insert(format!("{t:#x}:0x70a08231{:0>64}", format!("{pool:x}")), Some(format!("0x{v:064x}")));
            book.insert(format!("{t:#x}:0x95d89b41"), None);
        }
        let x = json!({ "family": e.family.id, "address": pool, "token0": e.pool.token0, "token1": e.pool.token1, "source": SRC_ENUM, "block": 1, "live": true });
        let x: UniPool = serde_json::from_value(x).unwrap();
        rows.push((x.key(), serde_json::to_string(&x).unwrap()));
        refs.push(e.pool.reference.clone());
        s.u.reg.update(&e.pool.reference, |e| (e.valid, e.asleep) = (true, true));
    }
    let (url, asked, _) = universe_npm_common::node(book).await;
    for (n, v) in
        [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 9_000_000)]
    {
        universe_npm_common::set(&s.p, n, Scope::Global, json!(v)).await;
    }
    for (n, v) in [
        ("bsc.node_http_url", json!(url)),
        ("dex.multicall3", json!(MC)),
        ("dex_dex.universe_rps", json!(100_000)),
        (EVERY, json!(1)),
    ] {
        universe_rate_common::set(&s.p, n, v).await;
    }
    store::set_on(&s.p.ctx, rows).await.unwrap();
    s.u.prices.anchor(usdt);
    let (t, _rx) = start(&s.p);
    lap(&s.p).await;
    assert!(asked.load(Ordering::SeqCst) >= 6, "остатки не спрошены");
    let risen = s.u.reg.depth().held().risen().clone();
    assert_eq!(risen.take(refs.iter()), vec![1], "перечитать просят не те пулы");
    // Следующие круги: деньги прежние — просить некого.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert!(risen.take(refs.iter()).is_empty(), "деньги прежние, а пул снова просят перечитать");
    t.abort();
}

#[tokio::test]
async fn recheck_waits_behind_everyone_in_the_queue() {
    let p = Parts::new(route_common::ctx().await);
    universe_npm_common::set(&p, "dex_dex.universe_rps", Scope::Venue("bsc_dex".into()), json!(100)).await;
    let ctx = p.service_ctx();
    let order = Arc::new(Mutex::new(Vec::new()));
    let place = |name: &'static str| {
        let (ctx, order) = (ctx.clone(), order.clone());
        async move {
            let sv = ctx.service.clone().unwrap();
            service_pace::wait(&ctx, &sv, 30).await.unwrap();
            order.lock().unwrap().push(name);
        }
    };
    place("занял очередь").await;
    let mut work = vec![tokio::spawn(service_pace::last(place("перепроверка")))];
    for name in ["волны", "ещё волны"] {
        tokio::time::sleep(Duration::from_millis(30)).await;
        work.push(tokio::spawn(place(name)));
    }
    for w in work {
        w.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), ["занял очередь", "волны", "ещё волны", "перепроверка"]);
}
