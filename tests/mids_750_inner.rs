//! Файл: tests/mids_750_inner.rs
//! Что проверяет: решение 750, суд С5 — пулы пути, где монеты сделки НЕТ, на паре случая SPCXB (tests/mids_750_common), которая теряет
//! 3 % в обе стороны:
//! - USDT → MARSCOIN → SPCXB → X: налог пары в цену не входит, план был бы на 3 % лучше сети и выиграл бы отбор — путь не берётся, с
//!   причиной, берётся исправный; продажа — так же;
//! - продажа купленного такой путь берёт; пороги входа у прочих пулов — как до решения 750: на стороне Sell сняты, на Buy держатся;
//! - перепроверка кошельком сделки монеты прочего пула меняет сделке налоги пулов, а не вердикт промежуточной.
//!
//! Условное: монета X и её пара с SPCXB. Кто вызывает: cargo test. От чего зависит: tests/{mids_750_common, route_common}.

mod mids_750_common;
mod route_common;

use alloy_primitives::{Address, U256, address};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{CheckState, CoinCheck, PoolRef, PoolState, Quote, Side, VenueId};
use arb::gateway::errors::GatewayResult;
use arb::gateway::exit_scope;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::deal_taxes::DealTax;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::quote::graph_route;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;
use mids_750_common::{BACK, MARS, PAIR, PCS, SPCXB, USDT, asset, facts, pool_taxes, scene, set, zero};

const X: Address = address!("0xf700000000000000000000000000000000000001");
const X_PAIR: PoolRef = PoolRef::Contract(address!("0x00000000000000000000000000000000000000f7"));

/// Сцена случая и пара «X — SPCXB» без налога, X ≈ 1 USDT.
async fn place(spcxb_first: bool) -> Parts {
    let p = scene(spcxb_first).await;
    set(&p, "smart.max_splits", json!(1)).await;
    p.tokens.remember_decimals(X, 18);
    let PoolRef::Contract(at) = X_PAIR else { panic!("адрес") };
    let mut e = route_common::base("pancakeswap_v2", Some(2500), at, X, SPCXB);
    let units = |n: u64| U256::from(n) * U256::from(10u64).pow(U256::from(18u64));
    (e.pool.state, e.ticker) = (PoolState::V2 { reserve0: units(10_000), reserve1: units(1_540_000) }, "X".into());
    assert_eq!(e.pool.token0, SPCXB);
    p.registry.put(e);
    facts(&p, &X_PAIR, pool_taxes(Decimal::ZERO, Decimal::ZERO));
    p
}

async fn quote(p: &Parts, side: Side) -> GatewayResult<Quote> {
    let (q, taxes) = (p.quoting(), zero());
    let v = Via { q: &q, coin: X, usdt: USDT, side, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
    let names = Names { usdt: (USDT, "USDT"), coin: (X, "X"), mids: &p.mids, gas: "BNB" };
    graph_route::quote(&v, &names, &asset("X", X), Decimal::from(500), U256::from(50_000_000u64)).await
}

fn pools(q: &Quote) -> Vec<PoolRef> {
    q.route.as_ref().unwrap().legs.iter().flat_map(|l| l.hops.iter().map(|h| h.pool.clone())).collect()
}

fn close(p: &Parts, r: &PoolRef) {
    p.checks.update_pool(r, |f| (f.quoter.buy, f.quoter.sell) = (Some(Err("закрыт тестом".into())), Some(Err("закрыт тестом".into()))));
}

#[tokio::test]
async fn a_tax_the_price_does_not_have_closes_the_route() {
    for first in [true, false] {
        for side in [Side::Buy, Side::Sell] {
            let p = place(first).await;
            let order = |mut l: Vec<PoolRef>| {
                if side == Side::Sell {
                    l.reverse();
                }
                l
            };
            // Покупка: без налога путь через MARSCOIN лучше прямого пула SPCXB. Продажа: прямой лучше и так, поэтому закрыт сразу.
            if side == Side::Sell {
                close(&p, &BACK);
            }
            facts(&p, &PAIR, pool_taxes(Decimal::ZERO, Decimal::ZERO));
            let best = quote(&p, side).await.unwrap_or_else(|e| panic!("{side:?}: {}", e.message));
            assert_eq!(pools(&best), order(vec![PCS, PAIR, X_PAIR]), "{side:?}, SPCXB первым = {first}");
            facts(&p, &PAIR, pool_taxes(Decimal::from(3), Decimal::from(3)));
            if side == Side::Buy {
                let next = quote(&p, side).await.unwrap_or_else(|e| panic!("{side:?}: {}", e.message));
                assert_eq!(pools(&next), vec![BACK, X_PAIR], "SPCXB первым = {first}");
                close(&p, &BACK);
            }
            let why = quote(&p, side).await.map(|q| pools(&q)).expect_err("исправного пути нет").message;
            assert!(why.contains("в этом пуле 3% в цену не входит"), "{side:?}: {why}");
            // Купленное продать надо: путь остаётся, выход проверит проба перед отправкой.
            if side == Side::Sell {
                let sold = exit_scope::scope(None, quote(&p, side)).await.unwrap_or_else(|e| panic!("выход: {}", e.message));
                assert_eq!(pools(&sold).len(), 3, "SPCXB первым = {first}");
                assert!(pools(&sold).contains(&PAIR));
            }
        }
    }
}

#[tokio::test]
async fn entry_limits_of_other_pools_at_an_exit_are_as_before() {
    for first in [true, false] {
        let p = place(first).await;
        close(&p, &BACK);
        for n in ["tax.max_buy_pct", "tax.max_sell_pct"] {
            p.ctx.settings.set(n, Scope::Global, Some(json!("1")), "тест").await.unwrap();
        }
        // SPCXB → MARSCOIN: SPCXB первым — пара (MARSCOIN, SPCXB), сторона Buy; иначе — Sell.
        let got = exit_scope::scope(None, quote(&p, Side::Sell)).await.map(|q| pools(&q));
        match first {
            true => assert!(got.expect_err("сторона Buy").message.contains("tax.max_buy_pct")),
            false => assert!(got.unwrap_or_else(|e| panic!("сторона Sell: {}", e.message)).contains(&PAIR)),
        }
    }
}

#[tokio::test]
async fn a_deal_wallet_check_of_a_mid_changes_pools_not_the_verdict() {
    let p = place(true).await;
    let failed = |ticker: &str, a: Address| CoinCheck {
        venue: VenueId("bsc_dex".into()), asset: asset(ticker, a), taxes: CheckState::Failed { reason: "проба кошелька сделки".into() },
        source: "тест".into(), checked_at: None, wait: None,
    };
    let seen = pool_taxes(Decimal::from(4), Decimal::from(4));
    for (ticker, a) in [("SPCXB", SPCXB), ("MARSCOIN", MARS)] {
        let pools = [(PAIR, Some(seen.clone()))].into();
        p.checks.put_deal("сделка", a, DealTax { account: "счёт".into(), check: failed(ticker, a), pools });
    }
    let (mut q, taxes) = (p.quoting(), zero());
    q.checks = p.checks.with_deal("сделка", Some("счёт"));
    assert_eq!(q.checks.pool_arc(&PAIR).taxes, Some(seen), "налоги пула — кошелька сделки");
    assert!(matches!(q.checks.coin(&SPCXB).unwrap().taxes, CheckState::Failed { .. }), "монета сделки — её вердикт");
    let v = Via { q: &q, coin: SPCXB, usdt: USDT, side: Side::Sell, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
    v.mid_ok(&Mid { address: MARS, ticker: "MARSCOIN".into() }).expect("промежуточная — по общей проверке");
}
