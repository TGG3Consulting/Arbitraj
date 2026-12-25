//! Файл: tests/universe_thin_669.rs
//! Что проверяет: решение 669 — подключённый спящий пул, у которого изменились деньги, перечитывает его пачка (pools/depth_review.rs run)
//! от сигнала до конца: полное чтение с узла, полная подписка вместо «только ликвидность», второе чтение на её блоке — пул
//! слушается, и состояние в реестре — с узла. Пул, который узел не отдал, остаётся спать и ждёт следующего круга, а не следующей минуты.
//!
//! Пары — запись Uniswap V2 (tests/data/universe_rate_640); условное: в реестре у них до чтения почти нет денег, вторую пару узел
//! не отдаёт. Кто вызывает: cargo test. От чего зависит: tests/{universe_rate_common, universe_batch_common, universe_npm_common}.

mod route_common;
mod universe_batch_common;
mod universe_npm_common;
mod universe_rate_common;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use alloy_primitives::U256;
use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::timeout;

use arb::core::types::{PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::admit::Members;
use arb::venues::bsc_dex::pools::depth_review::Review;
use arb::venues::bsc_dex::pools::group::{Group, Topics};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::session_lanes::EventLanes;
use arb::venues::bsc_dex::pools::universe_pools;
use universe_batch_common::{BLOCK, found, node};
use universe_npm_common::MC;
use universe_rate_common::{USDT, WETH_USDT, scene, set};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_rereads_its_sleeping_pool_and_listens_to_it_again() {
    let s = scene(false).await;
    let rich: Entry = s.u.reg.get(&WETH_USDT).unwrap();
    let other =
        s.u.reg.snapshot().iter().find(|e| e.usdt == USDT && e.pool.reference != WETH_USDT).map(|e| (**e).clone()).unwrap();
    let PoolState::V2 { reserve0, reserve1 } = rich.pool.state else { panic!("не V2") };
    let ask = |r: &PoolRef| {
        let PoolRef::Contract(a) = r else { panic!("пара без адреса") };
        format!("{a:#x}:0x0902f1ac")
    };
    let full = format!("0x{reserve0:064x}{reserve1:064x}{:064x}", 1);
    let book = HashMap::from([(ask(&WETH_USDT), Some(full)), (ask(&other.pool.reference), None)]);
    let (http, _, seen) = universe_npm_common::node(book).await;
    let (ws, asked) = node().await;
    for (n, v) in
        [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 9_000_000)]
    {
        universe_npm_common::set(&s.p, n, Scope::Global, json!(v)).await;
    }
    for (n, v) in [
        ("bsc.node_ws_url", json!(ws)),
        ("bsc.node_http_url", json!(http)),
        ("dex.multicall3", json!(MC)),
        ("dex_dex.universe_rps", json!(100_000)),
        ("bsc.pool_events_source", json!("ws")),
        ("venue.ws_silence_ms", json!(600_000)),
        ("dex.shallow_pools_per_pair", json!(0)),
    ] {
        set(&s.p, n, v).await;
    }
    let list = [rich, other];
    for e in &list {
        let dust = PoolState::V2 { reserve0: U256::from(1_000_000), reserve1: U256::from(1_000_000) };
        s.u.reg.update(&e.pool.reference, |e| (e.pool.state, e.valid, e.asleep) = (dust, true, true)).unwrap();
    }
    let (out, _events) = mpsc::channel(4096);
    let p = universe_pools::build(&s.p, &s.u, out, None);
    p.heads.observe(BLOCK);

    // Пачка: оба пула слушаются только по добавлению ликвидности.
    let mut g = Group::open(&p, "пачка").await.unwrap();
    let mut m = Members {
        pools: list.iter().map(found).collect(),
        deep: vec![false; 2],
        missing: Vec::new(),
        abandoned: Vec::new(),
        loaded: true,
    };
    g.set(&m.pools, vec![0, 1], Topics::Liquidity).await.unwrap();
    asked.lock().unwrap().clear();
    let mut r = Review::new(&p);
    let refs = list.each_ref().map(|e| e.pool.reference.clone());
    let risen = s.u.reg.depth().held().risen().clone();
    risen.add(refs.clone());
    risen.announce();
    let one = timeout(Duration::from_secs(60), r.turn(&p)).await.expect("сигнала пачке нет");
    assert!(r.run(&p, &mut g, &mut m, &mut EventLanes::new()).await.is_ok(), "пересмотр прерван");
    drop(one);

    assert_eq!(m.deep, [true, false], "проснуться должен только прочитанный");
    let e = s.u.reg.get(&WETH_USDT).unwrap();
    assert!(e.valid && !e.asleep);
    assert!(
        matches!(e.pool.state, PoolState::V2 { reserve0: a, reserve1: b } if (a, b) == (reserve0, reserve1)),
        "состояние не с узла"
    );
    assert!(s.u.reg.get(&refs[1]).unwrap().asleep);
    assert_eq!((g.full.as_ref().map(|x| x.1.clone()), g.liquidity.as_ref().map(|x| x.1.clone())), (Some(vec![0]), Some(vec![1])));
    let log: Vec<String> = asked.lock().unwrap().iter().map(|a| a.1.clone()).filter(|m| m != "eth_blockNumber").collect();
    assert_eq!(log, ["eth_subscribe", "eth_subscribe", "eth_unsubscribe"], "подписки пачки");
    assert!(seen.lock().unwrap().contains(&ask(&refs[1])), "второй пул не спрошен");
    assert_eq!(risen.woken(), 1);

    // Непрочитанный: до нового круга о нём не напоминают.
    risen.announce();
    assert!(timeout(Duration::from_millis(300), r.turn(&p)).await.is_err(), "непрочитанный пул просят снова в том же круге");
    risen.turn(&HashSet::from([refs[1].clone()]));
    risen.announce();
    drop(timeout(Duration::from_secs(60), r.turn(&p)).await.expect("в новом круге непрочитанный не вернулся"));
    assert_eq!(risen.take(refs.iter()), vec![1]);
}
