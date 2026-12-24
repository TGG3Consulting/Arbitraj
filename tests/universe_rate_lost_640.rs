//! Файл: tests/universe_rate_lost_640.rs
//! Что делает: решение 640-б — пул курса «WETH — USDT» временно недостоверен (чтение пачки, depth_sync.rs freeze):
//! 4. пул один: пропал и вернулся в срок dex_dex.rate_lost_s — переоценок зависимых 0, сигнала пачкам нет (переподписок 0);
//! 10. пулов несколько, пропал самый глубокий, другие живы — то же;
//! 12. срок вышел, других изменений нет — владелец графа просыпается сам: запись снята, рёбер со встречным WETH в графе нет.
//!
//! Пары — запись r11; второй и третий пулы курса — условные копии.
//! Кто вызывает: cargo test. От чего зависит: tests/universe_rate_common, arb::venues::bsc_dex::pools::graph_owner.

mod route_common;
mod universe_rate_common;

use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use arb::venues::bsc_dex::pools::{graph_owner, rate_held};
use universe_rate_common::{Scene, WETH, WETH_USDT, copy, scene, set};

fn valid(s: &Scene, on: bool) {
    s.u.reg.update(&WETH_USDT, |e| e.valid = on).unwrap();
}

/// Пул курса пропал и вернулся: круги оценивают только его, курс прежний, пачкам сигнала нет.
fn gone_and_back(s: &Scene) {
    let mut w = s.start();
    let held = s.u.reg.depth().held();
    let (first, moves) = (s.generation(WETH), held.moves());
    assert!(first != 0);
    held.announce();
    let rx = held.watch();
    for on in [false, true, false, true] {
        valid(s, on);
        assert_eq!(s.round(&mut w).evaluated.len(), 1, "достоверен: {on}");
        held.announce();
    }
    assert_eq!((s.generation(WETH), held.moves()), (first, moves));
    assert!(!rx.has_changed().unwrap(), "пачкам нечего пересматривать");
}

#[tokio::test]
async fn the_only_rate_pool_comes_back_in_time() {
    gone_and_back(&scene(true).await);
}

#[tokio::test]
async fn the_deepest_rate_pool_comes_back_in_time_while_others_live() {
    let s = scene(true).await;
    let e = s.u.reg.get(&WETH_USDT).unwrap();
    s.u.reg.put(copy(&e, 11, (1, 50)));
    s.u.reg.put(copy(&e, 12, (1, 200)));
    gone_and_back(&s);
}

/// Ждать условия до 20 с. Паника — не дождались.
async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..2000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались за 20 с: {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_end_of_the_term_wakes_the_graph_owner_itself() {
    let s = scene(true).await;
    set(&s.p, rate_held::LOST, json!(1)).await;
    let (out, _events) = mpsc::channel(64);
    graph_owner::ensure(&s.c, &s.u.reg, &s.u.tokens, out);
    let bg = s.u.reg.graph_cache().bg().clone();
    let edges = || bg.load().map_or(0, |g| g.graph.edge_ids(WETH).len());
    until("граф вселенной с пулами WETH", || s.generation(WETH) != 0 && edges() > 10).await;
    let moves = s.u.reg.depth().held().moves();

    valid(&s, false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(s.generation(WETH) != 0 && edges() > 10, "до срока курс держится");
    // Других изменений нет: круг начинает сам владелец.
    until("запись снята по сроку", || s.generation(WETH) == 0).await;
    until("рёбер со встречным WETH нет", || edges() == 0).await;
    assert_eq!(s.u.reg.depth().held().moves(), moves + 1);
}
