//! Файл: tests/bsc_dex_rate_memo.rs
//! Что делает: решение арбитра 29.11.2026 (ветка claude/settle-base-feed, пункт C) — память выходов пулов курса
//! (quote/rate_memo.rs) при переводе глубины в USD даёт ТОЧНО тот же итог, что расчёт без памяти, и считает меньше
//! свопов. РЕАЛЬНЫЕ записи маршрута CAKE (tests/route_common: routes_2026-10-29 и 10-30). Пул CAKE–BTCB (встречный
//! CAKE) переводится через ДВА пула курса CAKE–USDT (PancakeSwap V3 и Uniswap V3):
//! (1) пул курса PancakeSwap получил состояние записи 10-30 (новое поколение), Uniswap — прежний: глубина CAKE–BTCB с
//!     памятью = глубине нового реестра без памяти бит в бит; свопов с памятью меньше (повторён только изменившийся
//!     пул), без памяти — по обоим; граф целиком (рёбра и глубина каждого пула) — тот же, что сборка заново;
//! (2) сменились настройки (поколение Store::generation) — память не берётся: свопов столько же, сколько без памяти,
//!     итог тот же;
//! (3) пул курса Uniswap недостоверен — в перевод не идёт ни с памятью, ни без; итог тот же.
//! Замер числа свопов — Book::rate_swaps (счётчик книги; тот же идёт в запись dex.graph_build «свопов курса»).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::{graph, registry, depth_book}, quote::rate_memo, tests/route_common.

mod route_common;

use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::registry::Registry;

use route_common::{CAKE_BTCB_UNI, CAKE_USDT_PCS, CAKE_USDT_UNI};

/// Новый реестр с теми же записями (без памяти глубины и курса).
fn fresh_copy(p: &Parts) -> Registry {
    let r = Registry::default();
    for e in p.registry.all() {
        r.put(e);
    }
    r
}

/// Глубина пула `r` в реестре `reg` и сколько свопов курса на неё ушло. Паника — глубина не считается.
fn depth_swaps(
    p: &Parts,
    reg: &Registry,
    r: &PoolRef,
) -> (arb::venues::bsc_dex::quote::depth_band::Band, u64) {
    let s0 = reg.depth().rate_swaps();
    let e = reg.get(r).expect("пул записи");
    let d = reg
        .depth()
        .depth(&p.ctx, reg, &p.tokens, &e, 18)
        .expect("глубина считается");
    (d.band, reg.depth().rate_swaps() - s0)
}

/// Граф обоих реестров совпадает: число рёбер и глубина каждого пула. Паника — расхождение.
fn same_graph(p: &Parts, a: &Registry, b: &Registry) {
    let ga = graph::build(&p.ctx, a, &p.tokens, 18).unwrap();
    let gb = graph::build(&p.ctx, b, &p.tokens, 18).unwrap();
    assert_eq!(ga.len(), gb.len(), "граф — те же рёбра");
    for e in a.all() {
        let r = &e.pool.reference;
        assert_eq!(
            a.depth().last(r).map(|x| x.band),
            b.depth().last(r).map(|x| x.band),
            "глубина {r:?} с памятью = без памяти"
        );
    }
}

#[tokio::test]
async fn rate_memo_exact_and_fewer_swaps() {
    let p = route_common::parts_from("tests/data/routes_2026-10-29").await;
    let later = route_common::parts_from("tests/data/routes_2026-10-30").await;
    let reg = &p.registry;
    graph::build(&p.ctx, reg, &p.tokens, 18).unwrap();
    let cake_btcb = PoolRef::Contract(CAKE_BTCB_UNI);

    // (1) Сменился один из двух пулов курса — реальное состояние следующего дня.
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let mut n = reg.get(&r).unwrap();
    n.pool.state = later.registry.get(&r).unwrap().pool.state;
    reg.put(n);
    let (band, with_memo) = depth_swaps(&p, reg, &cake_btcb);
    let f = fresh_copy(&p);
    let (fband, without) = depth_swaps(&p, &f, &cake_btcb);
    assert_eq!(band, fband, "память курса = расчёт заново");
    assert!(with_memo > 0, "изменившийся пул курса посчитан заново");
    assert!(
        with_memo < without,
        "свопов с памятью {with_memo} меньше, чем без неё {without}"
    );
    eprintln!("CAKE–BTCB: свопов курса с памятью {with_memo}, без памяти {without}");
    same_graph(&p, reg, &f);

    // (2) Сменились настройки — память курса не берётся. Чтобы ключ глубины сменился, меняется и пул курса Uniswap.
    p.ctx
        .settings
        .set(
            "log.pool_events_lost_interval_s",
            Scope::Global,
            Some(json!(60)),
            "тест",
        )
        .await
        .unwrap();
    let u = PoolRef::Contract(CAKE_USDT_UNI);
    reg.update(&u, |e| e.valid = false);
    let (band, with_memo) = depth_swaps(&p, reg, &cake_btcb);
    let f = fresh_copy(&p);
    let (fband, without) = depth_swaps(&p, &f, &cake_btcb);
    assert_eq!(band, fband);
    assert_eq!(with_memo, without, "после смены настроек — полный расчёт");

    // (3) Uniswap снова достоверен (новое поколение) — с памятью повторён только он.
    reg.update(&u, |e| e.valid = true);
    let (band, with_memo) = depth_swaps(&p, reg, &cake_btcb);
    let f = fresh_copy(&p);
    let (fband, without) = depth_swaps(&p, &f, &cake_btcb);
    assert_eq!(band, fband);
    assert!(with_memo < without, "{with_memo} < {without}");
    same_graph(&p, reg, &f);
}
