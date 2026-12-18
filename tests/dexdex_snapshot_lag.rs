//! Файл: tests/dexdex_snapshot_lag.rs
//! Что делает: суды С-5-2, С-5-3 (П1–П4 review-5, этап 5 DEX ↔ DEX) — изменения и снимок ФОНОВОГО графа вселенной
//! (quote/cycle_uni_graph.rs prepare, ветка graph_read::active) с НАСТОЯЩИМ владельцем графа вселенной
//! (pools/graph_owner.rs ensure: полная сборка, затем накопительные круги graph_round.rs) на записанных данных:
//! пулы — tests/data/routes_2026-10-29 (блок 130521896; route_common), новое состояние пула WBNB-USDT V2 «каждый
//! блок» — его записанные состояния двух блоков (routes_2026-10-30 и routes_2026-10-29 по очереди), без правки чисел:
//! (1) П1: владелец запущен, dex.graph_background = нет — путь вселенной не включается; «да» — включается;
//! (2) ветка сравнения со снимком фонового графа: пул изменился, снимок старше — по старому снимку не перебирается,
//!     откладывается с поколением, снятым в момент изменения;
//! (3) П3: пул меняется каждый блок, владелец публикует накопительным кругом с отставанием на блок — отложенный пул
//!     перебирается в следующем проходе, хотя изменился снова (не откладывается навсегда);
//! (4) П4 (б): снимки с новыми состояниями пула опубликованы накопительным кругом владельца (Snapshot.full = нет).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, universe_link, pools::{graph, graph_owner},
//! quote::{cycle_uni_graph, cycle_wait}}.

mod route_common;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph::{self, Graph};
use arb::venues::bsc_dex::pools::graph_owner;
use arb::venues::bsc_dex::pools::graph_snap::Snapshot;
use arb::venues::bsc_dex::quote::cycle_uni_graph::prepare;
use arb::venues::bsc_dex::quote::cycle_wait::Memory;
use arb::venues::bsc_dex::universe_link::live;
use route_common::*;

/// Поколение рёбер пула `x` в графе (наименьшее). Ошибок нет.
fn gen_in(g: &Graph, x: &PoolRef) -> Option<u64> {
    (0..g.len()).filter(|&i| g.edge(i).entry.pool.reference == *x).map(|i| g.edge(i).entry.state_gen).min()
}

/// Ждать снимка владельца, где пул `x` не старше поколения `want`. Ошибок нет (паника — не опубликован за 10 с).
async fn published(p: &Parts, x: &PoolRef, want: u64) -> Arc<Snapshot> {
    let bg = p.universe().reg.graph_cache().bg().clone();
    for _ in 0..1000 {
        if let Some(s) = bg.load().filter(|s| gen_in(&s.graph, x).is_some_and(|g| g >= want)) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("владелец не опубликовал снимок с поколением {want} пула за 10 с");
}

/// Блок: записанное состояние пула WBNB-USDT V2 (запись `dir`) у рынка, рынок считает глубину (И1). Возвращает:
/// поколение пула. Ошибок нет.
fn block(p: &Parts, dir: &str) -> u64 {
    let got = load(dir);
    p.registry.put(v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT));
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p.registry.get(&PoolRef::Contract(WBNB_USDT_V2)).unwrap().state_gen
}

#[tokio::test]
async fn background_snapshot_branch_and_every_block_pool() {
    let p = parts().await;
    // Суд С-7-1 (Б1): путь вселенной — только когда она готова считать (universe_ready.rs): пределы перебора и верх входа.
    for (n, v) in [("dex_dex.enum_max_branches", 100_000), ("dex_dex.enum_max_ms", 60_000), ("money.max_per_trade_usd", 100)] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(json!(v)), "тест").await.unwrap();
    }
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка"); // глубина рыночных пулов (И1)
    let u = p.universe();
    let (tx, _rx) = tokio::sync::mpsc::channel(64);
    graph_owner::ensure(&p.ctx, &u.reg, &u.tokens, tx);
    // Суд С-8-4: служба вселенной работает (как после начала её сеанса).
    u.running.store(true, std::sync::atomic::Ordering::Release);
    // (1) П1: владелец запущен, режим выключен — путь вселенной не включается; включён — включается.
    assert!(u.reg.graph_cache().bg().started());
    assert!(!live(&p.ctx, &u), "dex.graph_background = нет, а путь вселенной включён");
    p.ctx.settings.set("dex.graph_background", Scope::Venue("bsc_dex".into()), Some(json!(true)), "тест").await.unwrap();
    let x = PoolRef::Contract(WBNB_USDT_V2);
    let g0 = p.registry.get(&x).unwrap().state_gen;
    published(&p, &x, g0).await;
    assert!(live(&p.ctx, &u), "фоновый граф включён и запущен, а путь вселенной выключен");
    let q = p.quoting_of(&u, false);
    let own = Mutex::new(HashSet::new());
    let mut m = Memory::default();
    let first = prepare(&q, &mut m, &own, 18).expect("первый проход");
    assert!(first.hydrated && first.now.contains(&x), "первый проход — все пулы по снимку владельца");
    // (2)–(4): блоки с записанными состояниями пула по очереди; перед каждым владелец догнал прошлое изменение.
    let dirs = ["tests/data/routes_2026-10-30", "tests/data/routes_2026-10-29"];
    let mut rounds = 0;
    for k in 0..4 {
        let had = m.pending.get(&x).copied();
        let g = block(&p, dirs[k % 2]);
        let r = prepare(&q, &mut m, &own, 18).expect("проход");
        let seen = gen_in(&r.snap, &x).expect("пул в снимке");
        // Снимок прохода старше изменения (владелец узнаёт о нём только из меток этого прохода).
        assert!(seen < g, "блок {k}: снимок прохода не старше изменения — ветка отставания не проверена");
        // (2) первый блок: отложенного нет — по старому снимку не перебирается; (3) дальше: отложенный прошлым
        // проходом (снимок его видит) перебирается, хотя пул изменился снова.
        assert_eq!(had.is_some(), k > 0, "блок {k}: прошлое изменение не отложено");
        assert_eq!(r.now.contains(&x), k > 0, "блок {k}: решение по снимку неверно");
        assert_eq!(m.pending.get(&x), Some(&(g, g)), "блок {k}: не отложен с поколением снятия");
        let s = published(&p, &x, g).await;
        rounds += usize::from(!s.full);
    }
    assert!(rounds > 0, "снимки с новыми состояниями пула — не накопительным кругом владельца");
}
