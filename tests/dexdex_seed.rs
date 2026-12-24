//! Файл: tests/dexdex_seed.rs
//! Что делает: решение 572 (этап 2 DEX ↔ DEX, 4.1.4а проекта; судьи З1, И1, Н19, К17) — засев вселенной пулов рыночным
//! реестром на НАСТОЯЩЕЙ записи маршрута CAKE (tests/data/routes_2026-10-29, блок 130521896, рекордер record_route.js;
//! общий разбор — tests/route_common): шесть пулов рынка (V2 + Pancake/Uniswap V3) с проверками.
//! Проверяется:
//! (1) граф вселенной с пустым своим реестром и peer = рынок содержит те же рёбра (пул, токены) и те же глубины, что
//!     граф рынка; запросов к узлу нет (граф строится из памяти — узла в тесте нет);
//! (2) книга глубины рынка, её слоты, счётчик расчётов, записи и версия рыночного реестра побайтно те же после
//!     построения графа вселенной (И1: только peek);
//! (3) пул, добавленный рынком без посчитанного слота, в графе вселенной пропущен до следующего поколения; после
//!     расчёта рынком — есть; версия вселенной растёт от записи рынка;
//! (4) follow: первый вызов — все пулы рынка, затем только изменённые, новые и ушедшие; owner_of у рынка — сам рынок;
//! (5) итоги проверок: монета и факты пула рынка видны во вселенной; запись вселенной не меняет поколение рынка;
//! (6) Tokens::universe — список и decimals рынка, usdt() — та же расчётная монета; рыночный Tokens не меняется;
//! (7) вход-фильтр проверок (Н7, pools/only.rs): у рынка — всё, у вселенной — только отобранные круги.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{pools::{graph, registry, registry_peer}, check::state, tokens}, route_common.

mod route_common;

use std::collections::{BTreeSet, HashMap, HashSet};

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::check::fresh::Fresh;
use arb::venues::bsc_dex::check::state::Checks;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::registry::Registry;
use arb::venues::bsc_dex::tokens::Tokens;
use route_common::*;

/// Рёбра графа: (пул, токен a, токен b, глубина покупки, глубина продажи) — отсортированы.
fn edges(g: &graph::Graph, reg: &Registry) -> BTreeSet<String> {
    (0..g.len())
        .map(|i| {
            let e = g.edge(i);
            let r = &e.entry.pool.reference;
            let d = reg.owner_of(r).depth().last(r).expect("глубина ребра есть");
            format!("{r:?} {} {} {} {}", e.a, e.b, d.band.buy, d.band.sell)
        })
        .collect()
}

/// Отпечаток рыночного реестра и книги: записи, версия, слоты, число расчётов.
fn print(reg: &Registry) -> (String, u64, String, u64) {
    let mut all: Vec<String> = reg.all().iter().map(|e| format!("{e:?}")).collect();
    all.sort();
    let mut slots: Vec<String> = reg
        .refs()
        .iter()
        .map(|r| format!("{r:?} {:?}", reg.depth().last(r)))
        .collect();
    slots.sort();
    (all.join("\n"), reg.version(), slots.join("\n"), reg.depth().calcs())
}

#[tokio::test]
async fn universe_graph_equals_market_graph_without_touching_market() {
    let p = parts().await;
    let gm = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    assert!(gm.len() >= 6, "граф рынка из записи пуст");
    let before = print(&p.registry);
    let u = Registry::universe("bsc_dex", Some(p.registry.clone()));
    let tu = Tokens::universe(Some(&p.tokens), &[]);
    let gu = graph::build(&p.ctx, &u, &tu, 18).expect("граф вселенной");
    assert_eq!(edges(&gm, &p.registry), edges(&gu, &u), "засев дал другой граф");
    assert_eq!(before, print(&p.registry), "вселенная изменила реестр или книгу рынка");
    assert!(u.snapshot().is_empty(), "вселенная записала пулы рынка к себе");
    assert_eq!(u.snapshot_all().len(), p.registry.snapshot().len());
    // Н19: у рынка владелец служебных полей — он сам.
    let r = PoolRef::Contract(WBNB_USDT_V2);
    assert!(std::ptr::eq(p.registry.owner_of(&r), &p.registry));
    assert!(u.is_peer(&r) && u.contains(&r) && u.get(&r).is_some() && u.entry(&r).is_some());
}

#[tokio::test]
async fn new_market_pool_waits_for_market_slot_and_follow_marks_changes() {
    let p = parts().await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).unwrap();
    let u = Registry::universe("bsc_dex", Some(p.registry.clone()));
    let tu = Tokens::universe(Some(&p.tokens), &[]);
    let mut seen = HashMap::new();
    let first: HashSet<PoolRef> = u.follow(&mut seen).into_iter().collect();
    let all: HashSet<PoolRef> = p.registry.refs().into_iter().collect();
    assert_eq!(first, all, "первый follow — все пулы рынка");
    assert!(u.follow(&mut seen).is_empty(), "без изменений рынка follow пуст");
    // Рынок перечитал пул (новое состояние → новое поколение): слот глубины рынка на старом поколении.
    let r = PoolRef::Contract(WBNB_USDT_V2);
    let v0 = u.version();
    let mut e = p.registry.get(&r).unwrap();
    if let arb::core::types::PoolState::V2 { reserve0, .. } = &mut e.pool.state {
        *reserve0 += alloy_primitives::U256::from(1u64);
    }
    p.registry.put(e);
    assert!(u.version() > v0, "версия вселенной не выросла от записи рынка");
    assert_eq!(u.follow(&mut seen), vec![r.clone()], "follow: только изменённый пул");
    let gu = graph::build(&p.ctx, &u, &tu, 18).unwrap();
    let in_graph = |g: &graph::Graph| (0..g.len()).any(|i| g.edge(i).entry.pool.reference == r);
    assert!(!in_graph(&gu), "пул без слота рынка на новом поколении попал в граф вселенной");
    // Рынок посчитал на своём пути — пул во вселенной на следующем построении.
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).unwrap();
    let gu = graph::build(&p.ctx, &u, &tu, 18).unwrap();
    assert!(in_graph(&gu), "пул рынка после расчёта слота не попал в граф вселенной");
    // Рынок отписал пул — follow отдаёт ушедший.
    p.registry.retain(|e| e.pool.reference != r);
    assert_eq!(u.follow(&mut seen), vec![r]);
}

#[tokio::test]
async fn checks_and_tokens_seeded_read_only() {
    let p = parts().await;
    let cu = Checks::with_peer(p.checks.clone());
    let gen_m = p.checks.generation();
    assert!(cu.coin(&CAKE).is_some(), "налоги монеты рынка не видны во вселенной");
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    assert_eq!(cu.pool(&r).gas_buy, Some(120_000), "факты пула рынка не видны во вселенной");
    assert_eq!(cu.generation(), gen_m);
    cu.update_pool(&PoolRef::Contract(CAKE_BTCB_UNI), |f| f.gas_sell = Some(1));
    assert_eq!(p.checks.generation(), gen_m, "запись вселенной сменила поколение рынка");
    assert_eq!(p.checks.pool(&PoolRef::Contract(CAKE_BTCB_UNI)).gas_sell, Some(120_000));
    assert!(cu.generation() > gen_m);
    let before = p.tokens.all();
    let tu = Tokens::universe(Some(&p.tokens), &[]);
    assert_eq!(tu.usdt(&p.ctx).unwrap(), p.tokens.usdt(&p.ctx).unwrap());
    assert_eq!(tu.decimals_known(WBNB), Some(18));
    assert_eq!(p.tokens.all(), before, "рыночный Tokens изменился");
}

#[tokio::test]
async fn only_filter_keeps_everything_for_market_and_selected_for_universe() {
    let p = parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let mut pools = p.pools(tx);
    let all = p.registry.refs();
    // Рынок (only = None): проверяется всё, тот же список.
    assert_eq!(pools.check_refs(), all);
    assert_eq!(pools.check_matching(|_| true).len(), all.len());
    assert!(pools.keeps_token(&CAKE));
    // Вселенная: только отобранные круги (Н7).
    let sel = arb::venues::bsc_dex::pools::only::Selected::default();
    let keep = PoolRef::Contract(CAKE_USDT_PCS);
    sel.set(HashSet::from([keep.clone()]), HashSet::from([USDT]));
    pools.only = Some(sel);
    assert_eq!(pools.check_refs(), vec![keep.clone()]);
    assert_eq!(pools.check_matching(|_| true).len(), 1);
    assert!(pools.check_matching(|e| e.pool.reference != keep).is_empty());
    // Решение 639: сигнал «пул готов» берёт те же пулы, а не весь реестр; отобранный пул не своего реестра — не берётся.
    assert_eq!(Fresh::default().due(&pools, |_| false), vec![keep.clone()]);
    pools.reg = Registry::universe("bsc_dex", Some(p.registry.clone()));
    assert!(pools.reg.contains(&keep) && pools.check_refs().is_empty());
    assert_eq!((pools.reg.own_len(), p.registry.own_len()), (0, all.len()));
    assert!(pools.keeps_token(&USDT) && !pools.keeps_token(&CAKE));
}
