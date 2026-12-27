//! Файл: tests/nocex_579_stage3.rs
//! Что делает: решение 579, этап 3 (nocex/design.md §4, §9) — тесты на НАСТОЯЩИХ записях шести пулов BSC
//! (routes_2026-10-29, route_common; без моков):
//! - Т5 (курс): база без пути к якорю в пределах dex.route_max_hops — составная оценка через ближайшую ликвидную монету
//!   (quote/bases_liquid.rs): при hops = 1 у BTCB пути к USDT нет, ближайшая ликвидная — WBNB (dex.native_wrapped),
//!   выход = to_anchor(WBNB) от выхода лестницы WBNB на сумме BTCB; при hops = 2 — прежний usd_path.rs to_anchor (тот же
//!   выход, что до правки). Оценка на записи Ethereum — nocex_579_t6_record.rs; план ядра и цена обмена — TASKS;
//! - Т11 (Н7, A9): Tokens::usdt рынка прежний (тикер venue.quote_asset из подписки); у Tokens вселенной якорь —
//!   закреплённый dex.settlement_contract (tokens_universe.rs pin_anchor), даже если списка монет с ним нет; смена
//!   адреса действует на лету (вселенная создана до неё).
//!
//! - A5: пул записи без курса обоих токенов после конца прохода волн — остров (спит, счётчик islands); пул с курсом
//!   (якорь) — в повтор (pools/universe_island.rs);
//! - pg 4 / Б6: пул, впервые подключённый этапом 3 (метка depth_gate::mark), включает гейт глубины для круга с ним —
//!   итог гейта = стороны книги глубины записи (cycle_rate.rs side), круг без такого пула меток не видит.
//!
//! - В1: проход всех пар не меняет запись пула, уже известного uni_pool (источник прежний — метки этапа 3 нет), новый
//!   пул — с источником SRC_PAIRS (настоящая universe.sqlite).
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{pools::graph,
//! quote::{bases_liquid, cycle_rate, usd_path}, tokens}.

mod route_common;

use alloy_primitives::{Address, U256};
use serde_json::json;

use arb::core::types::Asset;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::core::types::PoolRef;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::{universe_allpairs, universe_island, universe_store};
use arb::venues::bsc_dex::pools::universe_store::UniPool;
use arb::venues::bsc_dex::quote::depth_gate;
use arb::venues::bsc_dex::quote::route_paths::{RoutePath, Step};
use arb::venues::bsc_dex::quote::bases_convert::told;
use arb::venues::bsc_dex::quote::bases_liquid::{Liquid, Via};
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::usd_path::Ladder;
use arb::venues::bsc_dex::tokens::Tokens;
use route_common::*;

/// Настройка площадки записи. Ошибок нет (паника — тест).
async fn set(p: &Parts, name: &str, v: serde_json::Value) {
    p.ctx.settings.set(name, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
}

#[tokio::test]
async fn t5_composite_rate_through_nearest_liquid() {
    let p = parts_from("tests/data/routes_2026-10-29").await;
    set(&p, "dex.native_wrapped", json!(format!("{WBNB:#x}"))).await;
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф записи");
    let rates = Rates::new_split(&g, &p.registry);
    let one = U256::from(10u64).pow(U256::from(18u64));
    let ctx = &p.ctx;

    // hops = 1: у BTCB пути к якорю нет — составная оценка через WBNB.
    set(&p, "dex.route_max_hops", json!(1)).await;
    let lad = Ladder::new(ctx, &g, USDT).expect("лестница якоря");
    assert!(!lad.reaches(BTCB) && lad.reaches(WBNB), "запись: BTCB без пула к USDT, WBNB — с пулом");
    let liq = Liquid::new(ctx, &lad);
    assert_eq!(liq.via(ctx, &g, &lad, BTCB), Via::Liquid(WBNB));
    let (out, via) = liq.to_anchor(ctx, (&g, &rates, &lad), (BTCB, one), true).expect("составная оценка BTCB");
    let lw = Ladder::new(ctx, &g, WBNB).expect("лестница WBNB");
    let mid = lw.to_anchor(ctx, &g, &rates, (BTCB, one), true).expect("BTCB → WBNB");
    let want = lad.to_anchor(ctx, &g, &rates, (WBNB, mid), true).expect("WBNB → USDT");
    assert_eq!((out, via), (want, Via::Liquid(WBNB)));
    assert!(!out.is_zero());

    // Время котировок обмена выручки — в строке итога прохода (релиз 1223): проверок не было — строка прежняя.
    let mut line = ("итог".to_string(), json!({}));
    told(&liq, &mut line);
    assert_eq!(line, ("итог".to_string(), json!({})));
    *liq.spent.lock().unwrap() = (2, std::time::Duration::from_millis(37));
    told(&liq, &mut line);
    assert_eq!(line.0, "итог Обмен выручки составных баз: проверок 2 за 37 мс.");
    assert_eq!(line.1["convert"], json!({"checks": 2, "ms": 37}));

    // hops = 2: путь к якорю есть — прежний to_anchor, тот же выход.
    set(&p, "dex.route_max_hops", json!(2)).await;
    let lad2 = Ladder::new(ctx, &g, USDT).expect("лестница якоря");
    let liq2 = Liquid::new(ctx, &lad2);
    assert_eq!(liq2.via(ctx, &g, &lad2, BTCB), Via::Direct);
    let old = lad2.to_anchor(ctx, &g, &rates, (BTCB, one), true).expect("прежний to_anchor");
    assert_eq!(liq2.to_anchor(ctx, (&g, &rates, &lad2), (BTCB, one), true), Some((old, Via::Direct)));
    eprintln!("nocex_579_t5: 1 BTCB → USDT: hops=1 через WBNB {out}, hops=2 прежний {old}");
}

#[tokio::test]
async fn t11_market_usdt_unchanged_universe_anchor_pinned() {
    let p = parts_from("tests/data/routes_2026-10-29").await;
    let u = p.universe(); // вселенная создана ДО закрепления — якорь должен смениться на лету
    // Рынок: тикер venue.quote_asset из подписки — как до этапа 3.
    assert_eq!(p.tokens.usdt(&p.ctx).expect("рынок"), USDT);
    // Вселенная без закрепления — прежнее правило.
    let fake: Address = "0x00000000000000000000000000000000000000f1".parse().unwrap();
    let seed = [Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) }];
    assert_eq!(Tokens::universe(None, &seed).pin_anchor(&p.ctx).usdt(&p.ctx).expect("без закрепления"), USDT);
    // Закреплён — якорь вселенной именно он, даже без строки в списке монет.
    set(&p, "dex.settlement_contract", json!(format!("{USDT:#x}"))).await;
    let other = [Asset { chain: None, ticker: "CAKE".into(), contract: Some(fake) }];
    assert_eq!(Tokens::universe(None, &other).pin_anchor(&p.ctx).usdt(&p.ctx).expect("закреплён"), USDT);
    assert_eq!(p.tokens.usdt(&p.ctx).expect("рынок после закрепления"), USDT);
    // На лету: смена dex.settlement_contract без перезапуска — котировка вселенной берёт новый якорь.
    assert_eq!(p.quoting_of(&u, false).tokens.usdt(&p.ctx).expect("вселенная"), USDT);
    set(&p, "dex.settlement_contract", json!(format!("{fake:#x}"))).await;
    assert_eq!(p.quoting_of(&u, false).tokens.usdt(&p.ctx).expect("вселенная на лету"), fake);
}

/// Пул записи как пул вселенной (адрес и токены — записанные). Ошибок нет.
fn uni(address: Address, token0: Address, token1: Address) -> UniPool {
    let family = "pancakeswap-v3-bsc".into();
    UniPool { family, address, token0, token1, source: "hub".into(), block: 0, live: true, id: None, multi: false, cand: None }
}

#[tokio::test]
async fn a5_island_sleeps_priced_stays_pending() {
    let p = parts_from("tests/data/routes_2026-10-29").await;
    let u = p.universe();
    u.prices.anchor(USDT);
    let (island, priced) = (uni(CAKE_BTCB_UNI, CAKE, BTCB), uni(WBNB_USDT_V2, WBNB, USDT));
    let keep = universe_island::split(&p.ctx, &u, vec![island, priced.clone()]).await;
    assert_eq!(keep, vec![priced], "пул с курсом (якорь) — в повтор, остров — спать");
    assert_eq!(u.status().islands, 1);
}

#[tokio::test]
async fn stage3_pool_turns_depth_gate_on() {
    let p = parts_from("tests/data/routes_2026-10-29").await;
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф записи");
    let rates = Rates::new_split(&g, &p.registry);
    let step = |pool: Address| {
        let i = (0..g.len()).find(|&i| g.edge(i).entry.pool.reference == PoolRef::Contract(pool)).expect("пул в графе");
        let e = g.edge(i).clone();
        let (a, b) = (e.a, e.b);
        Step { edge: e, token_in: a, token_out: b }
    };
    let path = RoutePath { steps: vec![step(CAKE_BTCB_UNI)] };
    let plain = RoutePath { steps: vec![step(WBNB_USDT_V2)] };
    let venue = p.ctx.place.id;
    assert!(!depth_gate::stage3(venue, &path));
    depth_gate::mark(venue, PoolRef::Contract(CAKE_BTCB_UNI));
    assert!(depth_gate::stage3(venue, &path) && !depth_gate::stage3(venue, &plain));
    let s = &path.steps[0];
    let i = g.edge_ids(s.token_in).iter().copied().find(|&i| g.edge(i).entry.pool.reference == s.edge.entry.pool.reference).unwrap();
    let deep = rates.side(&g, i, s.token_in).is_some_and(|x| x.1);
    assert_eq!(depth_gate::deep(&g, &rates, &path).is_ok(), deep, "итог гейта = сторона книги глубины записи");
}

#[tokio::test]
async fn v1_known_pool_keeps_source_new_pool_marked() {
    let c = ctx().await;
    let mut known = uni(CAKE_BTCB_UNI, CAKE, BTCB);
    known.source = "tail".into();
    universe_store::save_pools(&c, std::slice::from_ref(&known)).await.expect("запись пула хвоста");
    let mut again = known.clone();
    again.source = universe_allpairs::SRC_PAIRS.into();
    let mut new = uni(BTCB_WBNB_PCS, BTCB, WBNB);
    new.source = universe_allpairs::SRC_PAIRS.into();
    let got = universe_allpairs::fresh(&c, vec![again, new.clone()]).await.expect("чтение uni_pool");
    assert_eq!(got, vec![known, new], "известный — прежняя запись, новый — метка этапа 3");
}
