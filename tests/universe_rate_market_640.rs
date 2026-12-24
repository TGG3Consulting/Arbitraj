//! Файл: tests/universe_rate_market_640.rs
//! Что делает: решение 640-б — «WETH — USDT» есть только у рынка (пары записи r11, глубину своих пулов рынок посчитал):
//! 5. сумма пробы в WETH есть и равна формуле пары — через неё идут налоги, сверка с квотером, пробный проход и крючки (quote/rate_uni.rs,
//!    quote/side_fit.rs cap); круг USDT → WETH → USDC → USDT найден. Без курса с шагом ни того, ни другого;
//! 14. источник WETH для пробы — рыночный пул, запрос баланса один, сколько бы пулов со встречным WETH ни было; то же для USDT;
//! - сторона подключённого пула сменилась — прежняя отметка сверки, слот глубины и итоги проверок не действуют.
//!
//! Узел — заглушка: сеть 1 и баланс больше любой пробы; запросы считает.
//! Кто вызывает: cargo test. От чего зависит: tests/universe_rate_common, axum, arb::venues::bsc_dex::{check, pools, quote}.

mod route_common;
mod universe_rate_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy_primitives::{Address, U256, address};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::check::source_uni;
use arb::venues::bsc_dex::check::taxes_util::Sources;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::{graph, universe_sides};
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::{cycle_rank, rate, rate_uni, select, side_fit};
use universe_rate_common::{Scene, USDT, WETH, WETH_USDT, market_depth, pairs, place, set, unset};

const USDC: Address = address!("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48");
const USDC_WETH: PoolRef = PoolRef::Contract(address!("0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc"));

/// Пары записи у вселенной, «WETH — USDT» — только у рынка.
async fn split(on: bool) -> Scene {
    let s = place(on).await;
    for e in pairs(&s.c) {
        if e.pool.reference == WETH_USDT { s.p.registry.put(e) } else { s.u.reg.put(e) }
    }
    market_depth(&s);
    s
}

#[tokio::test]
async fn the_market_rate_prices_probes_and_opens_the_circle() {
    let probe = U256::from(20_000_000u64);
    for on in [false, true] {
        let s = split(on).await;
        let got = rate_uni::probe(&s.c, &s.u.reg, USDT, WETH, probe);
        let e = s.u.reg.get(&USDC_WETH).unwrap();
        assert_eq!(e.usdt, WETH);
        assert_eq!(side_fit::cap(&s.c, &s.u.reg, USDT, 6, &e).is_ok(), on, "сумма сверки и отбора мелких");
        let g = graph::build(&s.c, &s.u.reg, &s.t, 6).expect("граф вселенной");
        let mut rates = Rates::new_split(&g, &s.u.reg);
        let paths = cycle_rank::top(&s.c, &g, &mut rates, USDT, 3, 20, None).paths;
        let through = paths.iter().any(|p| p.steps.iter().any(|h| h.edge.entry.pool.reference == WETH_USDT));
        if on {
            let pool = s.p.registry.get(&WETH_USDT).unwrap();
            let want = rate::best_in(&s.p.ctx, std::slice::from_ref(&pool), WETH, USDT, probe).unwrap();
            assert_eq!(got.unwrap(), want);
            assert!(!g.between(USDC, WETH).is_empty() && !g.between(WETH, USDT).is_empty());
            assert!(through, "круга через рыночный пул нет: {} путей", paths.len());
        } else {
            assert!(got.is_err() && g.between(USDC, WETH).is_empty());
        }
    }
}

/// Узел-заглушка. Возвращает: адрес и счётчик вызовов eth_call.
async fn node() -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let one = move |v: &Value| {
        let r = match v["method"].as_str().unwrap_or_default() {
            "eth_chainId" => json!("0x1"),
            "eth_call" => {
                n.fetch_add(1, Ordering::SeqCst);
                json!(format!("{:#066x}", U256::from(10).pow(U256::from(30))))
            }
            _ => Value::Null,
        };
        json!({"jsonrpc": "2.0", "id": v["id"], "result": r})
    };
    let reply = move |Json(b): Json<Value>| {
        let r = b.as_array().map_or_else(|| one(&b), |l| l.iter().map(&one).collect());
        async move { Json(r) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    (url, calls)
}

#[tokio::test]
async fn the_probe_source_asks_one_balance_however_many_pools_the_hub_has() {
    let s = split(true).await;
    let (url, calls) = node().await;
    set(&s.p, "bsc.node_http_url", json!(url)).await;
    unset(&s.p, "dex.multicall3").await; // Баланс — прямым вызовом: ответ заглушки проще.
    assert!(s.with_counter(WETH) > 5000 && s.with_counter(USDT) > 200);
    let deep = |e: &arb::venues::bsc_dex::pools::registry::Entry| {
        matches!(select::deep_side(&s.c, &s.u.reg, &s.t, e, 6, select::Need::Any), Ok(None))
    };
    let src = Sources::default();
    let PoolRef::Contract(market) = WETH_USDT else { panic!("адрес") };
    let weth = source_uni::pick(&s.c, &s.u.reg, &src, WETH, None, U256::from(1u64), deep).await.unwrap();
    assert_eq!((weth, calls.load(Ordering::SeqCst)), (Some(market), 1), "самый глубокий пул WETH — рыночный");
    // Второй вопрос за проход — из памяти; проверяемый пул источником не бывает.
    source_uni::pick(&s.c, &s.u.reg, &src, WETH, None, U256::from(1u64), deep).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let usdt = source_uni::pick(&s.c, &s.u.reg, &src, USDT, None, U256::from(1u64), deep).await.unwrap();
    assert_eq!((usdt, calls.load(Ordering::SeqCst)), (Some(market), 2));
    assert_eq!(source_uni::pick(&s.c, &s.u.reg, &src, USDT, Some(market), U256::from(1u64), deep).await.unwrap(), None);
}

#[tokio::test]
async fn a_flipped_pool_forgets_what_was_known_about_its_sides() {
    let s = split(true).await;
    // Условное: прежде пул был подключён другой стороной — монета WETH, встречный USDC.
    s.u.reg.update(&USDC_WETH, |e| (e.coin, e.usdt) = (WETH, USDC)).unwrap();
    s.u.reg.set_verified(&USDC_WETH, 3);
    s.u.checks.update_pool(&USDC_WETH, |f| f.gas_buy = Some(1));
    let e = s.u.reg.get(&USDC_WETH).unwrap();
    let _ = s.u.reg.depth().depth(&s.c, &s.u.reg, &s.t, &e, 6);
    let found = |coin: Address| Found {
        family: e.family, reference: USDC_WETH, token0: e.pool.token0, token1: e.pool.token1, coin,
        fee_pips: None, tick_spacing: None, bin_step: None, key: None, hooks: None,
    };
    universe_sides::flipped(&s.u, &[found(WETH)]);
    assert_eq!((s.u.reg.verified().get(&USDC_WETH), s.u.reg.entry(&USDC_WETH).unwrap().valid), (3, true), "сторона прежняя");
    universe_sides::flipped(&s.u, &[found(USDC)]);
    assert_eq!(s.u.reg.verified().get(&USDC_WETH), 0);
    assert!(!s.u.reg.entry(&USDC_WETH).unwrap().valid && s.u.reg.depth().last(&USDC_WETH).is_none());
    assert_eq!(s.u.checks.pool_arc(&USDC_WETH).gas_buy, None);
}
