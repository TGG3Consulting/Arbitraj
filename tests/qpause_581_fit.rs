//! Файл: tests/qpause_581_fit.rs
//! Что делает: решение 581 (Б1, доделка) на записях tests/data/qpause_581_order — один последовательный тест (кэши привязки
//! рынков общие на процесс, параллельный тест сбил бы счёт запросов):
//! - В2: настоящие verify::run (верификация графа) и quoter_refetch::pinned (перечитывание) читают пул LLAMMA не большим
//!   числом запросов, чем до 581: уберут режим Order в любом из мест — запросов станет больше, тест упадёт;
//! - В1: при узкой dex.load_batch у пула на экране (pool_note) и в журнале причина «нужно N, задано M»; при N причины нет и
//!   формула перед сделкой доказана на тех же точках, что фоном; при N − 1 причина есть; запросов столько же, сколько без
//!   формулы;
//! - остановка Ambient: на блоках 26 584 873 (безопасный режим) и 26 588 797 (режим снят, обработчиков нет) чтение отказывает с
//!   причиной, она на экране; следующее чтение на блоке, где обмен идёт, снимает её — без перезапуска.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{exec::quoter_refetch, quote::verify, pools}, tests/qpause_581_order/{node, stand}.rs.
//! Настройки (задаёт stand): см. tests/qpause_581_order/stand.rs.

mod route_common;
#[path = "qpause_581_order/node.rs"]
mod node;
#[path = "qpause_581_order/stand.rs"]
mod stand;

use std::sync::Arc;

use alloy_primitives::U256;
use arb::core::types::{Asset, DexRoute, PoolState, Quote, RouteHop, RouteLeg, RouteMode, Side, TokenTaxes};
use arb::gateway::errors::ErrorCode;
use arb::venues::bsc_dex::exec::quoter_refetch;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::pools::load;
use arb::venues::bsc_dex::pools::pool_note::{self, FIT, HALT};
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::verify;
use arb::venues::bsc_dex::quote::via::Via;
use rust_decimal::Decimal;
use serde_json::Value;
use stand::{Stand, stand};

/// До решения 581: (запросов, шагов) чтения пула LLAMMA (tests/qpause_581_order.rs BASE).
const LLAMMA: (usize, usize) = (6, 5);

/// План покупки через один пул записи.
fn plan(e: &Entry) -> Quote {
    let hop = RouteHop {
        family: e.family.id.into(),
        kind: e.pool.kind,
        pool: e.pool.reference.clone(),
        fee_mode: None,
    };
    let leg = RouteLeg { share: Decimal::ONE, hops: vec![hop], expected_out: Decimal::ONE };
    let route = DexRoute {
        mode: RouteMode::Graph, legs: vec![leg], gas_units: 0, block: e.pool.block, executable: true, exec_note: None,
    };
    Quote {
        venue: e.pool.venue.clone(),
        asset: Asset { chain: None, ticker: e.ticker.clone(), contract: Some(e.coin) },
        side: Side::Buy,
        qty: Decimal::ONE,
        fillable_qty: Decimal::ONE,
        avg_price: Decimal::ONE,
        costs: vec![],
        route: Some(route),
        signal_route: None,
        pick: None,
        at: chrono::Utc::now(),
        cash: arb::core::types::Cash::Base,
        raw: None,
    }
}

/// В2: верификация графа и перечитывание — настоящими функциями пути сделки.
async fn trade_paths(rec: &Value, s: &Stand) {
    let q = s.p.quoting();
    q.heads.observe(s.h);
    let time = rec["blocks"][s.h.to_string()]["header"]["timestamp"].as_str().unwrap();
    let secs = u64::from_str_radix(time.trim_start_matches("0x"), 16).unwrap();
    q.heads.remember_time(s.h, BlockTime { secs, millis: secs * 1000 });
    let zero = Decimal::ZERO;
    let taxes = TokenTaxes { buy_pct: zero, sell_pct: zero, transfer_pct: zero };
    let dec = |t| s.p.tokens.decimals_known(t).unwrap();
    let e = &s.bg;
    let via = Via {
        q: &q, coin: e.coin, usdt: e.usdt, side: Side::Buy, taxes: &taxes, coin_dec: dec(e.coin), usdt_dec: dec(e.usdt),
    };
    let names = Names { usdt: (e.usdt, "USDT"), coin: (e.coin, "X"), mids: &q.mids, gas: "ETH" };
    s.node.take();
    // Вердикт не важен (цена плана условная) — важно, чем и сколько раз прочитан пул.
    Box::pin(verify::run(&via, &names, &plan(e), U256::ZERO, Decimal::from(1_000_000))).await.unwrap();
    assert_eq!(s.node.take(), LLAMMA, "quote/verify.rs run");
    let first = q.ctx.err(ErrorCode::QuoteMismatch, "расхождение (dex.quoter_max_diff_pct)");
    let got = Box::pin(quoter_refetch::pinned(&q, std::slice::from_ref(&e.pool.reference), first)).await.unwrap();
    assert_eq!(s.node.take(), LLAMMA, "exec/quoter_refetch.rs pinned");
    let fresh = got.pinned.unwrap();
    let PoolState::Llamma(st) = &fresh.pools[&e.pool.reference].pool.state else {
        panic!("не LLAMMA");
    };
    assert_eq!(st.exact, [true; 2]);
}

/// Доказанность и число доказанных точек.
fn proven(e: &Entry) -> ([bool; 2], [usize; 2]) {
    match &e.pool.state {
        PoolState::Ambient(s) => (s.exact, s.proven),
        PoolState::Llamma(s) => (s.exact, [0, 1].map(|i| if s.exact[i] { s.proven[i] } else { 0 })),
        PoolState::FluidDexLite(s) => (s.exact, [0; 2]),
        PoolState::YieldBasisPool(s) => (s.exact, [0; 2]),
        _ => panic!("вид без формулы"),
    }
}

/// В1: причина при узкой пачке, её число — верная граница.
async fn width(rec: &Arc<Value>, c: &Value) {
    let t = c["title"].as_str().unwrap();
    let s = stand(rec, c, 12).await;
    let note = |s: &Stand| pool_note::get(&s.p.ctx, &s.bg.pool.reference, FIT).map(|n| n.1);
    let Some(why) = note(&s) else {
        println!("{t}: помещается и при 12");
        assert_eq!(proven(&s.order().await), proven(&s.full().await), "{t}: 12");
        return;
    };
    assert!(why.ends_with("задано 12") && s.journaled("задано 12").await, "{t}: {why}");
    // «Не помещается» не глушит другую потерю того же пула: сменился код AMM.
    let mut other = s.bg.clone();
    if let PoolState::Llamma(st) = &mut other.pool.state {
        st.runtime.0[0] ^= 1;
        let reg = Registry::default();
        reg.put(other);
        assert_eq!(proven(&s.order_in(&reg).await).0, [false; 2]);
        assert!(s.journaled("сменился код AMM").await, "{t}");
    }
    let n: u64 = why.split("нужно ").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    println!("{t}: {why}");
    let wide = stand(rec, c, n).await;
    assert_eq!(note(&wide), None, "{t}: {n}");
    wide.off().await;
    let want = wide.node.take();
    let order = wide.order().await;
    assert_eq!(wide.node.take(), want, "{t}: {n}");
    assert_eq!(proven(&order), proven(&wide.full().await), "{t}: {n}");
    assert!(note(&stand(rec, c, n - 1).await).is_some(), "{t}: {}", n - 1);
}

/// Остановка площадки и её возврат.
async fn halted(rec: &Arc<Value>, c: &Value) {
    let s = stand(rec, c, 200).await;
    let note = || pool_note::get(&s.p.ctx, &s.bg.pool.reference, HALT).map(|n| n.1);
    for (b, why) in rec["stops"].as_array().unwrap().iter().zip(["безопасном режиме", "сняты обработчики"]) {
        let read = |b| load::refresh(&s.p.ctx, &s.p.tokens, &s.p.registry, &s.bg, b);
        let Err(e) = read(b.as_u64().unwrap()).await else {
            panic!("обмена нет — пул не должен читаться");
        };
        assert!(e.message.contains(why), "{}", e.message);
        assert!(note().is_some_and(|n| n.contains(why)));
        read(s.h).await.expect("обмен идёт — пул читается снова");
        assert_eq!(note(), None);
    }
    s.node.take();
}

#[tokio::test]
async fn trade_paths_width_and_halt() {
    let live = Arc::new(node::record("order_live_26693769_26693773.json.gz"));
    let ambient = Arc::new(node::record("order_ambient_26584860_26584864.json.gz"));
    let fluid = Arc::new(node::record("order_fluid_25928915_25928919.json.gz"));
    let lending = live["cases"].as_array().unwrap().iter().find(|c| c["title"] == "llamma-lending").unwrap();
    trade_paths(&live, &stand(&live, lending, 200).await).await;
    halted(&ambient, &ambient["cases"][0]).await;
    for rec in [&live, &ambient, &fluid] {
        for c in rec["cases"].as_array().unwrap() {
            width(rec, c).await;
        }
    }
}
