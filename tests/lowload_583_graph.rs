//! Файл: tests/lowload_583_graph.rs
//! Что делает: решение 583, части F и G (Т-г, Т-н8) на записи маршрута CAKE routes_2026-10-29 (tests/route_common —
//! шесть настоящих пулов на одном блоке, все стороны допущены: газ, сверка, налоги):
//! - F: с оценкой сторон (Rates::graded) при всех годных сторонах отбор тот же, что без неё (порядок годных прежний);
//!   сторона с итогом сверки «не прошла» — круги через неё вне отбора, причина в счётчике; сторона без газа — круги через
//!   неё после всех годных, её пул — в пулах «ждёт» (ярус 0 пробы);
//! - Т-н8: спящий пул — select и cycle_grade дают одну и ту же причину;
//! - бит fail (pools/quoter_marks.rs) у обеих сторон — пул вне графа; снят — вернулся;
//! - G: dex.pool_enabled = нет у DEX — её пулов нет в графе, строка выключенных в настройках графа; = да — вернулись.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{pools, quote}.

mod route_common;

use serde_json::json;

use arb::core::types::{PoolRef, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{dex_off, graph, graph_cache, quoter_marks};
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::{cycle_grade, cycle_rank, select};

use route_common::{CAKE_USDT_UNI, CAKE_WBNB_PCS, USDT};

/// Ключи отобранных кругов (пул и токен входа каждого шага). Ошибок нет.
fn keys(r: &cycle_rank::Ranked) -> Vec<Vec<(PoolRef, alloy_primitives::Address)>> {
    r.paths
        .iter()
        .map(|p| p.steps.iter().map(|s| (s.edge.entry.pool.reference.clone(), s.token_in)).collect())
        .collect()
}

/// Отбор по базовой USDT, длина до 4; graded — с оценкой сторон. Ошибок нет.
fn top(p: &Parts, graded: bool) -> cycle_rank::Ranked {
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф строится");
    let rates = Rates::new(&g, p.registry.depth());
    let mut rates = if graded { rates.graded(p.checks.clone()) } else { rates };
    cycle_rank::top(&p.ctx, &g, &mut rates, USDT, 4, 1000, None)
}

/// Сторона шага: вход — монета пула → продажа. Ошибок нет.
fn uses(r: &cycle_rank::Ranked, pool: alloy_primitives::Address, side: Side) -> bool {
    r.paths.iter().flat_map(|p| p.steps.iter()).any(|s| {
        let sell = s.token_in == s.edge.entry.coin;
        s.edge.entry.pool.reference == PoolRef::Contract(pool) && sell == (side == Side::Sell)
    })
}

#[tokio::test]
async fn graded_keeps_order_of_good_cycles() {
    let p = route_common::parts().await;
    let plain = top(&p, false);
    let graded = top(&p, true);
    assert!(!plain.paths.is_empty());
    assert_eq!(keys(&plain), keys(&graded), "все стороны годные — порядок прежний");
    assert_eq!((graded.bad, graded.waiting), (0, 0));
    assert!(graded.wait_pools.is_empty());
}

#[tokio::test]
async fn bad_side_out_waiting_side_last() {
    let p = route_common::parts().await;
    let uni = PoolRef::Contract(CAKE_USDT_UNI);
    p.checks.update_pool(&uni, |f| f.quoter.sell = Some(Err("расхождение с квотером".into())));
    let wbnb = PoolRef::Contract(CAKE_WBNB_PCS);
    p.checks.update_pool(&wbnb, |f| f.gas_buy = None);
    let plain = top(&p, false);
    let r = top(&p, true);
    assert!(uses(&plain, CAKE_USDT_UNI, Side::Sell), "без оценки круг через плохую сторону в отборе");
    assert!(!uses(&r, CAKE_USDT_UNI, Side::Sell), "плохая сторона — вне отбора");
    assert!(r.bad > 0);
    assert_eq!(r.bad_example.as_deref(), Some("расхождение с квотером"));
    // Ждущие круги (покупка CAKE в CAKE-WBNB без газа) — после всех годных.
    let tier = |steps: &[arb::venues::bsc_dex::quote::route_paths::Step]| {
        steps.iter().any(|s| s.edge.entry.pool.reference == wbnb && s.token_in != s.edge.entry.coin)
    };
    let tiers: Vec<bool> = r.paths.iter().map(|p| tier(&p.steps)).collect();
    assert!(tiers.iter().any(|t| *t), "ждущий круг в отборе");
    let first_wait = tiers.iter().position(|t| *t).unwrap();
    assert!(tiers[first_wait..].iter().all(|t| *t), "годные впереди ждущих: {tiers:?}");
    assert!(r.wait_pools.iter().any(|(x, _)| *x == wbnb));
}

#[tokio::test]
async fn sleeping_pool_same_reason_in_select_and_grade() {
    let p = route_common::parts().await;
    let uni = PoolRef::Contract(CAKE_USDT_UNI);
    p.registry.update(&uni, |e| e.asleep = true);
    let e = p.registry.get(&uni).unwrap();
    let q = p.quoting();
    let by_select = select::usable(&q, &e, Side::Buy, 18).unwrap_err();
    let facts = p.checks.pool_arc(&uni);
    let by_grade = cycle_grade::grade(&p.ctx, &e, &facts, Side::Buy).unwrap_err();
    assert_eq!(by_select, by_grade);
    assert_eq!(by_select, select::ASLEEP);
}

#[tokio::test]
async fn fail_bits_take_pool_out_of_graph() {
    let p = route_common::parts().await;
    let uni = PoolRef::Contract(CAKE_USDT_UNI);
    let has = |p: &Parts| {
        let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).unwrap();
        (0..g.len()).any(|i| g.edge(i).entry.pool.reference == uni)
    };
    assert!(has(&p));
    p.registry.set_verified(&uni, quoter_marks::fail(Side::Buy) | quoter_marks::fail(Side::Sell));
    assert!(!has(&p), "обе стороны отказаны — места пары нет");
    p.registry.set_verified(&uni, quoter_marks::bit(Side::Buy) | quoter_marks::bit(Side::Sell));
    assert!(has(&p), "сверка прошла — пул вернулся");
}

#[tokio::test]
async fn dex_off_on_the_fly() {
    let p = route_common::parts().await;
    let count = |p: &Parts, id: &str| {
        let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).unwrap();
        (0..g.len()).filter(|&i| g.edge(i).entry.family.id == id).count()
    };
    let before = count(&p, "uniswap_v3");
    let stamp = graph_cache::graph_settings(&p.ctx);
    assert!(before > 0);
    assert_eq!(dex_off::list(&p.ctx), "");
    let set = |v: bool| p.ctx.settings.set(dex_off::NAME, Scope::Dex("uniswap_v3".into()), Some(json!(v)), "тест");
    set(false).await.unwrap();
    assert!(dex_off::off(&p.ctx, "uniswap_v3"));
    assert_eq!(dex_off::list(&p.ctx), "uniswap_v3");
    assert_ne!(graph_cache::graph_settings(&p.ctx), stamp, "смена — новый ключ сборки графа");
    assert_eq!(count(&p, "uniswap_v3"), 0);
    assert!(count(&p, "pancakeswap_v3") > 0, "прочие DEX на месте");
    set(true).await.unwrap();
    assert_eq!(count(&p, "uniswap_v3"), before);
    assert_eq!(graph_cache::graph_settings(&p.ctx), stamp);
}
