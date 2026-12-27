//! Файл: tests/asleep_session_694.rs
//! Что проверяет: решение 694 на живой сессии пачки (pools/session.rs run, узел HTTP и WebSocket — tests/asleep_common/net.rs):
//! - пачка будит 50 пулов, а рабочему пулу той же пачки пришёл обмен: он разобран между пересмотрами, а не после всех;
//! - пул назвали, пока пачка переподключалась: приём снял его из набора, и следующий сигнал о нём доходит.
//!
//! Пулы — 51 пара PancakeSwap V2 с USDT записи market_asleep_2026-12. Условное: до пробуждения резервов нет, задержка узла 100 мс, обмен
//! рабочего пула — лог Sync с резервом на единицу больше записанного. Кто вызывает: cargo test. От чего зависит: tests/asleep_common.

mod asleep_common;
mod route_common;

use std::time::{Duration, Instant};

use alloy_primitives::{U256, keccak256};
use serde_json::json;
use tokio::task::JoinHandle;

use arb::core::types::{PoolRef, PoolState};
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::session;
use asleep_common::{HEAD, Stand, answers, file, found, sleeping, stand, text};

type Pools = Vec<(Found, String)>;

/// Пары записи.
fn pairs(n: usize) -> Vec<Entry> {
    let list = file("pools.json");
    let one = |x: &serde_json::Value| {
        let r = PoolRef::Contract(text(&x[0]).parse().unwrap());
        sleeping("pancakeswap_v2", Some(2500), r, text(&x[1]), PoolState::V2 { reserve0: U256::ZERO, reserve1: U256::ZERO })
    };
    list["v2"].as_array().unwrap().iter().take(n).map(one).collect()
}

fn key(r: &PoolRef) -> String {
    format!("{:#x}:0x0902f1ac", r.address())
}

/// Резервов у пары нет.
fn dry(s: &Stand, e: &Entry) {
    s.net.put(key(&e.pool.reference), Some(format!("0x{}", "0".repeat(192))));
}

/// Резервы пары — записанные.
fn fill(s: &Stand, e: &Entry) {
    let k = key(&e.pool.reference);
    let v = answers()[&k].clone();
    s.net.put(k, v);
}

/// Сессия пачки в задаче; кончилась — отдаёт пулы.
fn session(s: &Stand, mut pools: Pools) -> JoinHandle<Pools> {
    let p = s.p.clone();
    tokio::spawn(async move {
        let _ = session::run(&p, "пачка", &mut pools, &mut None).await;
        pools
    })
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let from = Instant::now();
    while !f() {
        assert!(from.elapsed() < Duration::from_secs(30), "не дождались: {what}");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// Назвать пулы пачкам, как это делает круг.
fn name(s: &Stand, list: &[Entry]) {
    let risen = s.p.reg.depth().held().risen();
    risen.add(list.iter().map(|e| e.pool.reference.clone()));
    risen.announce();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_of_a_working_pool_does_not_wait_for_all_fifty() {
    let s = stand().await;
    s.set("dex.load_batch", json!(40)).await; // 20 пулов за пересмотр.
    let list = pairs(51);
    let (work, thin) = list.split_first().unwrap();
    for e in thin {
        dry(&s, e);
    }
    let t = session(&s, list.iter().map(found).collect());
    let state = |r: &PoolRef| s.p.reg.entry(r);
    until("приём пачки", || thin.iter().all(|e| state(&e.pool.reference).is_some_and(|e| e.asleep && e.valid))).await;
    let before = s.entry(&work.pool.reference);
    assert!(!before.asleep, "рабочий пул спит");
    let PoolState::V2 { reserve0, reserve1 } = before.pool.state else { panic!("не V2") };

    for e in thin {
        fill(&s, e);
    }
    s.head(HEAD + 1);
    s.net.delay(100);
    s.net.asked();
    name(&s, thin);
    tokio::time::sleep(Duration::from_millis(20)).await; // Первый пересмотр уже читает.
    s.net.log(json!({
        "address": work.pool.reference.address(), "topics": [keccak256("Sync(uint112,uint112)")],
        "data": format!("0x{:064x}{reserve1:064x}", reserve0 + U256::from(1)),
        "blockNumber": format!("{:#x}", HEAD + 1), "logIndex": "0x0", "transactionIndex": "0x0", "removed": false,
        "blockHash": format!("0x{:064x}", 1), "transactionHash": format!("0x{:064x}", 2),
    }));
    let sent = Instant::now();
    let want = PoolState::V2 { reserve0: reserve0 + U256::from(1), reserve1 };
    until("обмен рабочего пула", || state(&work.pool.reference).is_some_and(|e| e.pool.state == want)).await;
    let (took, awake) = (sent.elapsed(), thin.iter().filter(|e| !state(&e.pool.reference).unwrap().asleep).count());
    until("пробуждение всех", || thin.iter().all(|e| state(&e.pool.reference).is_some_and(|e| !e.asleep && e.valid))).await;
    let all = sent.elapsed();
    eprintln!("694: обмен рабочего пула разобран через {took:?}, к этому времени проснулось {awake} из 50; все 50 — через {all:?}");
    assert!(awake <= 20, "обмен ждал не один пересмотр: проснулось {awake}");
    assert_eq!(s.net.missing(), Vec::<String>::new());
    t.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_during_a_reconnect_does_not_mute_the_next_one() {
    let s = stand().await;
    let list = pairs(1);
    let r = list[0].pool.reference.clone();
    let asleep = || s.p.reg.entry(&r).is_some_and(|e| e.asleep && e.valid);
    dry(&s, &list[0]);
    let t = session(&s, list.iter().map(found).collect());
    until("первый приём", asleep).await;
    s.net.drop_ws();
    let pools = t.await.unwrap();
    assert!(!s.p.reg.entry(&r).unwrap().valid, "обрыв не заметили");

    // Соединения нет, сигнал слышать некому.
    name(&s, &list);
    let t = session(&s, pools);
    until("второй приём", asleep).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(asleep(), "пустой пул проснулся");

    fill(&s, &list[0]);
    s.head(HEAD + 1);
    name(&s, &list);
    until("пробуждение по новому сигналу", || s.p.reg.entry(&r).is_some_and(|e| !e.asleep && e.valid)).await;
    t.abort();
}
