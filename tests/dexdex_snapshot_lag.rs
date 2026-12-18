//! Файл: tests/dexdex_snapshot_lag.rs
//! Что делает: суд С-5-2 (П1–П3 review-5, этап 5 DEX ↔ DEX) — изменения и снимок ФОНОВОГО графа вселенной
//! (quote/cycle_uni_graph.rs prepare, ветка graph_read::active) на НАСТОЯЩЕЙ записи шести пулов BSC
//! (tests/data/routes_2026-10-29; route_common). Экземпляр с биржами: вселенная засеяна рыночным реестром; снимок
//! вселенной публикуется в тесте (как публикует владелец), поэтому его отставание от реестра управляемо:
//! (1) П1: при dex.graph_background = нет путь вселенной не включается (live = false) даже с запущенным владельцем;
//!     при «да» и владельце — включается;
//! (2) ветка сравнения со снимком фонового графа: пул WBNB-USDT V2 изменился, снимок старше — пул не перебирается по
//!     старому снимку, а откладывается с поколением, снятым в момент изменения;
//! (3) П3: пул меняется каждый блок, владелец отстаёт ровно на блок — пул перебирается КАЖДЫЙ проход (снимок видит
//!     самое раннее снятое изменение), а не откладывается навсегда; в отложенных — его последнее изменение.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, universe_link, pools::{graph, graph_cache,
//! graph_snap}, quote::{cycle_uni_graph, cycle_wait}}.

mod route_common;

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::json;

use arb::core::types::{PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::graph_cache::graph_settings;
use arb::venues::bsc_dex::pools::graph_snap::{Basis, Snapshot};
use arb::venues::bsc_dex::quote::cycle_uni_graph::prepare;
use arb::venues::bsc_dex::quote::cycle_wait::Memory;
use arb::venues::bsc_dex::universe_link::live;
use route_common::*;

/// Снимок графа вселенной по текущему состоянию (рынок сначала считает глубину своих пулов — И1), как публикует
/// владелец. Ошибок нет (паника — тест).
fn publish(p: &Parts) {
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let u = p.universe();
    let g = graph::build(&p.ctx, &u.reg, &u.tokens, 18).expect("граф вселенной");
    let bg = u.reg.graph_cache().bg();
    let snap = Snapshot {
        graph: std::sync::Arc::new(g),
        basis: Basis { settings: graph_settings(&p.ctx), usdt: USDT, usdt_dec: 18 },
        version: u.reg.version(),
        seq: bg.next_seq(),
        full: true,
        at: Instant::now(),
        at_utc: chrono::Utc::now(),
    };
    assert!(bg.publish(0, snap), "снимок вселенной не опубликован");
}

/// Блок: новое состояние пула WBNB-USDT V2 у рынка. Возвращает: его поколение. Ошибок нет.
fn block(p: &Parts) -> u64 {
    let r = PoolRef::Contract(WBNB_USDT_V2);
    let mut e = p.registry.get(&r).expect("пул записи");
    if let PoolState::V2 { reserve0, .. } = &mut e.pool.state {
        *reserve0 += alloy_primitives::U256::from(1u64);
    }
    p.registry.put(e);
    p.registry.get(&r).unwrap().state_gen
}

#[tokio::test]
async fn background_snapshot_branch_and_every_block_pool() {
    let p = parts().await;
    let u = p.universe();
    // (1) П1: владелец запущен, режим выключен — путь вселенной не включается.
    assert!(u.reg.graph_cache().bg().start_once());
    assert!(!live(&p.ctx, &u), "dex.graph_background = нет, а путь вселенной включён");
    p.ctx.settings.set("dex.graph_background", Scope::Venue("bsc_dex".into()), Some(json!(true)), "тест").await.unwrap();
    assert!(live(&p.ctx, &u), "фоновый граф включён и запущен, а путь вселенной выключен");
    publish(&p);
    let q = p.quoting_of(&u, false);
    let own = Mutex::new(HashSet::new());
    let mut m = Memory::default();
    let first = prepare(&q, &mut m, &own, 18).expect("первый проход");
    assert!(first.hydrated, "ветка фонового графа не выбрана");
    let x = PoolRef::Contract(WBNB_USDT_V2);
    assert!(first.now.contains(&x), "первый проход — все пулы");
    // (2) пул изменился, снимок старше — отложен с поколением снятия, не перебирается по старому снимку.
    let g1 = block(&p);
    let r = prepare(&q, &mut m, &own, 18).expect("проход");
    assert!(!r.now.contains(&x) && r.lag == 1, "изменение перебрано по старому снимку");
    assert_eq!(m.pending.get(&x), Some(&(g1, g1)), "отложен не с поколением снятия");
    // (3) каждый блок — новое состояние, владелец отстаёт ровно на блок: пул перебирается каждый проход.
    for _ in 0..4 {
        publish(&p); // снимок догнал прошлое снятое изменение
        let g = block(&p); // и уже новый блок
        let r = prepare(&q, &mut m, &own, 18).expect("проход");
        assert!(r.now.contains(&x), "пул, меняющийся каждый блок, не перебран");
        assert_eq!(m.pending.get(&x), Some(&(g, g)), "последнее изменение не отложено");
    }
    // Снимок догнал — пул перебран и из отложенных ушёл.
    publish(&p);
    let r = prepare(&q, &mut m, &own, 18).expect("проход");
    assert!(r.now.contains(&x) && !m.pending.contains_key(&x));
}
