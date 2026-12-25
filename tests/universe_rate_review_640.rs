//! Файл: tests/universe_rate_review_640.rs
//! Что делает: решение 640-б, 8 — массовое засыпание: пары записи r11 подключены глубокими (как без курса) пачками по 1000 уже после
//! сигнала владельца графа о курсе. Каждая пачка пересматривает свои пулы сразу, нового сигнала не дожидаясь (pools/depth_review.rs):
//! - пачки идут по одной: запросы их соединений на узле не перемешаны;
//! - каждая сменила подписки один раз — новая «все события», новая «только ликвидность», отписка от прежней;
//! - мелкие спят, глубокие слушаются; пул с курсом и нулевой глубиной в обе стороны целиком не слушается ни один; узел HTTP не спрошен ни разу (его адреса в сцене нет);
//! - потом курс сменился на шаг (условный обмен) — сигнал приходит снова;
//! - событие, разбудившее только что уснувший пул, сводка считает, разбудившее другой — нет.
//!
//! Мелкие «сверх порога» (dex.shallow_pools_per_pair) в сцене выключены: проверяется сама глубина.
//!
//! Узел WebSocket — заглушка: отвечает на сверку сети, подписку и отписку и помнит, какое соединение что просило.
//! Кто вызывает: cargo test. От чего зависит: tests/{universe_rate_common, universe_batch_common}, arb::venues::bsc_dex::pools.

mod route_common;
mod universe_batch_common;
mod universe_rate_common;

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::mpsc;

use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::session_lanes::EventLanes;
use arb::venues::bsc_dex::pools::universe_pools;
use arb::venues::bsc_dex::quote::depth_band;
use universe_batch_common::{batch, node, until};
use universe_rate_common::{WETH, WETH_USDT, scene, set, swap};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn batches_fall_asleep_one_by_one_and_resubscribe_once() {
    let s = scene(true).await;
    let (url, asked) = node().await;
    for (n, v) in [("bsc.node_ws_url", json!(url)), ("bsc.pool_events_source", json!("ws")), ("venue.ws_silence_ms", json!(600_000)), ("dex.shallow_pools_per_pair", json!(0))] {
        set(&s.p, n, v).await;
    }
    let (out, _events) = mpsc::channel(4096);
    let p = universe_pools::build(&s.p, &s.u, out, None);
    until("граф вселенной построен", || s.generation(WETH) != 0 && *s.u.reg.depth().held().watch().borrow() != 0).await;

    let list: Vec<Entry> = s.u.reg.snapshot().iter().map(|e| (**e).clone()).collect();
    let mut all = Vec::new();
    for (n, part) in list.chunks(1000).enumerate() {
        all.push(batch(&p, n, part).await);
    }
    let packs = all.len();
    assert_eq!((packs, asked.lock().unwrap().len()), (7, 7), "у каждой пачки одна подписка");
    asked.lock().unwrap().clear();

    let work = all.into_iter().map(|(mut g, mut m, mut r)| {
        let p = p.clone();
        tokio::spawn(async move {
            let one = r.turn(&p).await; // Сигнал был до подписки пачки.
            let done = r.run(&p, &mut g, &mut m, &mut EventLanes::new()).await;
            assert!(done.is_ok(), "пересмотр прерван");
            drop(one);
            (g, m, r)
        })
    });
    let mut kept = Vec::new();
    for w in work.collect::<Vec<_>>() {
        kept.push(tokio::time::timeout(Duration::from_secs(120), w).await.expect("пачка не дождалась очереди").unwrap());
    }

    let log = asked.lock().unwrap().clone();
    let idle: Vec<usize> = (0..packs).filter(|n| log.iter().all(|a| a.0 != *n)).collect();
    assert!(idle.is_empty(), "пачки не сменили подписки: {idle:?}");
    let mut order: Vec<usize> = log.iter().map(|a| a.0).collect();
    order.dedup();
    assert_eq!(order.len(), packs, "запросы пачек перемешаны: {order:?}");
    for (conn, (g, _, _)) in kept.iter().enumerate() {
        let mine: Vec<&str> = log.iter().filter(|a| a.0 == conn).map(|a| a.1.as_str()).collect();
        assert_eq!(mine, ["eth_subscribe", "eth_unsubscribe", "eth_subscribe"], "пачка {conn}");
        assert!(g.full.is_some() && g.liquidity.is_some());
    }
    assert_eq!(s.u.reg.depth().held().load().subs(), packs as u64);
    let (mut asleep, mut awake) = (0, 0);
    let next = s.c.next_block().map_err(|e| e.message);
    let mut one_of = [None, None];
    for (_, m, _) in &kept {
        for ((f, _), deep) in m.pools.iter().zip(&m.deep) {
            let e = s.u.reg.entry(&f.reference).unwrap();
            assert_eq!(e.asleep, !deep);
            if *deep { awake += 1 } else { asleep += 1 }
            one_of[usize::from(*deep)] = Some(f.reference.clone());
            let (buy, sell, _) = depth_band::band_units(&e, Decimal::from(2), &next).unwrap();
            // Без курса глубины нет — слушается, как раньше. Пара с самой USDT: курса у неё нет, пересмотр её не трогает — глубину считает
            // приём пачки (admit.rs finish), здесь его не было.
            let rated = s.generation(e.usdt) != 0;
            assert!(!deep || !rated || !buy.is_zero() || !sell.is_zero(), "нулевая глубина, а слушается целиком: {:?}", f.reference);
        }
    }
    assert!(asleep > 1000 && awake > 100, "спит {asleep}, слушается {awake}");

    let load = s.u.reg.depth().held().load();
    let was = load.reads();
    one_of.into_iter().flatten().for_each(|r| load.woken(&r));
    assert_eq!(load.reads(), was + 1, "считается только уснувший пул");

    let first = s.generation(WETH);
    swap(&s.u.reg, &WETH_USDT, 200);
    until("курс сменился на шаг", || s.generation(WETH) > first).await;
    drop(tokio::time::timeout(Duration::from_secs(60), kept[0].2.turn(&p)).await.expect("сигнала о новом курсе нет"));
}
