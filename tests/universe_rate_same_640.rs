//! Файл: tests/universe_rate_same_640.rs
//! Что делает: решение 640-б — накопительная карта графа вселенной равна собранной с нуля (самопроверка графа молчит), пока курс двигают и
//! слушатель вселенной, и рынок, а полная сборка идёт одновременно с кругами:
//! 3. серия обменов в пределах шага и сверх него, в своём пуле «WETH — USDT» и в рыночном; рынок досчитывает свою книгу и без нового
//!    поколения пула — после доводки расхождений 0;
//! 13. сменилась комиссия V2 (dex.v2_fee_pct): удержанные курсы заменены вместе со сбросом книги, карта сошлась.
//!
//! Обмены условные (формула пары по резервам записи r11), пул «WETH — USDT» рынка — копия записанного.
//! Кто вызывает: cargo test. От чего зависит: tests/universe_rate_common, arb::venues::bsc_dex::pools.

mod route_common;
mod universe_rate_common;

use std::collections::{HashMap, HashSet};

use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::{graph_diff, graph_full};
use universe_rate_common::{PER_EDGE, Scene, WETH, WETH_USDT, copy, market_depth, pairs, place, scene, swap};

/// Каждая сотая пара со встречным WETH и своя «WETH — USDT» — у рынка, остальные — у вселенной. Возвращает: сцену и рыночный пул курса.
async fn mixed() -> (Scene, PoolRef) {
    let s = place(true).await;
    let mut market = None;
    for (n, e) in pairs(&s.c).into_iter().enumerate() {
        if e.pool.reference == WETH_USDT {
            let twin = copy(&e, 7, (9, 10));
            market = Some(twin.pool.reference.clone());
            s.p.registry.put(twin);
        }
        if n % 100 == 0 && e.usdt == WETH { s.p.registry.put(e) } else { s.u.reg.put(e) }
    }
    market_depth(&s);
    (s, market.expect("пара WETH — USDT в записи"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_difference_while_the_rate_moves_during_a_full_build() {
    let (s, market) = mixed().await;
    let mut seen = HashMap::new();
    s.u.reg.follow(&mut seen);
    let mut inc = s.start();
    let (mut stood, mut moved) = (0, 0);
    // (сколько пришло в пул, сотых процента; в рыночный ли пул) — по два обмена на полную сборку.
    for (n, steps) in [[(3, false), (5, true)], [(200, false), (4, true)], [(6, false), (250, true)], [(150, true), (180, false)]].iter().enumerate() {
        let (c, reg, t, basis) = (s.c.clone(), s.u.reg.clone(), s.t.clone(), s.basis());
        let full = tokio::task::spawn_blocking(move || graph_full::build(&c, &reg, &t, basis, &|| true).unwrap().0);
        let mut since: HashSet<PoolRef> = HashSet::new();
        for (bp, theirs) in steps {
            let was = s.generation(WETH);
            if *theirs { swap(&s.p.registry, &market, *bp) } else { swap(&s.u.reg, &WETH_USDT, *bp) }
            s.u.reg.follow(&mut seen);
            since.extend(s.round(&mut inc).evaluated);
            if s.generation(WETH) == was { stood += 1 } else { moved += 1 }
            // Рынок досчитал свою книгу позже круга вселенной: состояние его пулов прежнее, глубина другая.
            market_depth(&s);
        }
        let full = full.await.unwrap();
        // Обмен, которого не видел ни один круг, — доводке.
        swap(&s.u.reg, &WETH_USDT, 90 + n as u64);
        since.extend(s.drain());
        let done = graph_full::reconcile(&s.c, &s.u.reg, &s.t, Some(inc), full, since, PER_EDGE, &|| true).map_err(|e| e.2).unwrap();
        assert_eq!(done.diff, Some(Vec::new()), "сборка {n}");
        inc = done.work;
        let again = graph_diff::diff(&inc.picture(), &s.full().picture());
        assert!(again.is_empty(), "сборка {n}, после доводки: {again:?}");
    }
    assert!(stood >= 2 && moved >= 3, "серия не проверяет оба случая: стоял {stood}, сменился {moved}");
}

#[tokio::test]
async fn a_new_v2_fee_replaces_the_held_rates() {
    let s = scene(true).await;
    let mut inc = s.start();
    let was = s.generation(WETH);
    s.p.ctx.settings.set("dex.v2_fee_pct", Scope::Dex("uniswap_v2".into()), Some(json!("0.25")), "тест").await.unwrap();
    s.u.reg.depth().invalidate(); // Как владелец графа при смене комиссии (graph_owner.rs).
    swap(&s.u.reg, &WETH_USDT, 1);
    let out = s.round(&mut inc);
    assert!(s.generation(WETH) > was, "курс WETH — по прежней комиссии");
    assert!(out.evaluated.len() > s.with_counter(WETH));
    let d = graph_diff::diff(&inc.picture(), &s.full().picture());
    assert!(d.is_empty(), "{d:?}");
}
