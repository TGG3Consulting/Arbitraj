//! Файл: tests/bsc_dex_bound_tangent_602.rs
//! Что проверяет: решение 602 (t159 рев.1, Т1) — прямые верха прибыли стороны DEX (venues/bsc_dex/frozen_upper.rs line,
//! quote/bound_dual.rs) на записанных пулах CAKE (routes_2026-10-29 и -30: V2, Pancake и Uniswap V3, WBNB и BTCB):
//! - НАСТОЯЩИЕ котировки (классика, умный режим, граф) на 1…50 000 CAKE в обе стороны не лучше каждой прямой — ни первой
//!   (ρ), ни касательных, построенных в ДРУГИХ точках (верность не зависит от точки), при множителях 1 и 0,61;
//! - касательная в своей точке не выше прямой ρ, а на больших объёмах — ниже;
//! - газ в скобках: разбиения продажи и покупки между двумя пулами (quote/pool_quote.rs swap) за вычетом газа каждого
//!   обмена не лучше прямой, в том числе когда все скобки отрицательны (малые объёмы).
//!
//! Газ, множители — сценарий. Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{frozen_upper, quote}, tests/route_common.

mod route_common;
mod upper_common;

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, Side, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::frozen_upper::line;
use arb::venues::bsc_dex::num::{to_decimal, to_units};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::bound_dual::{Net, PoolIn};
use arb::venues::bsc_dex::quote::pool_quote::swap;
use chrono::Utc;
use route_common::{BTCB, CAKE, CAKE_USDT_PCS, CAKE_USDT_UNI, USDT, WBNB};
use rust_decimal::Decimal;
use serde_json::json;
use upper_common::{Pair, ask, check_side, d, zero};

const ROUTER: &str = "0x0000000000000000000000000000000000000099";

async fn scene(dir: &str) -> Parts {
    let p = route_common::parts_from(dir).await;
    for (t, a) in [("BNB", WBNB), ("BTCB", BTCB)] {
        p.checks.set_coin(CoinCheck {
            venue: VenueId("bsc_dex".into()),
            asset: Asset {
                chain: None,
                ticker: t.into(),
                contract: Some(a),
            },
            taxes: CheckState::Known(zero()),
            source: "тест".into(),
            checked_at: Some(Utc::now()),
            wait: None,
        });
    }
    for (n, v) in [
        ("smart.universal_router", json!(ROUTER)),
        ("smart.permit2", json!(ROUTER)),
        ("dex.route_max_hops", json!(2)),
    ] {
        let at = Scope::Venue("bsc_dex".into());
        p.ctx.settings.set(n, at, Some(v), "тест").await.unwrap();
    }
    p
}

/// Монета записи.
fn pair() -> Pair {
    Pair {
        coin: (CAKE, 18),
        cash: (USDT, 18),
    }
}

#[tokio::test]
async fn real_quotes_never_beat_any_line() {
    let sizes = [1u32, 30, 500, 3_000, 20_000, 50_000].map(Decimal::from);
    for dir in [
        "tests/data/routes_2026-10-29",
        "tests/data/routes_2026-10-30",
    ] {
        let p = scene(dir).await;
        for side in [Side::Sell, Side::Buy] {
            let s = check_side(&p, pair(), side, &sizes).await;
            let (n, better) = (s.quotes, s.better);
            println!("{dir} {side:?}: котировок {n}, касательных теснее ρ {better}");
            assert_eq!(s.kinds, vec!["v2", "v3"]);
            assert!(s.beaten.is_empty() && s.refused.is_empty(), "{s:?}");
            assert!(n >= 10, "{dir} {side:?}: котировок мало {n}");
            assert!(better > 0, "{dir} {side:?}: касательные нигде не теснее ρ");
        }
    }
}

#[tokio::test]
async fn splits_with_gas_never_beat_line() {
    let p = scene("tests/data/routes_2026-10-29").await;
    let get = |a| p.registry.get(&PoolRef::Contract(a)).expect("пул");
    let pools = [get(CAKE_USDT_PCS), get(CAKE_USDT_UNI)];
    let gas = d("0.3");
    let q = p.quoting();
    for sell in [true, false] {
        let side = if sell { Side::Sell } else { Side::Buy };
        let rho = line(
            &q,
            &pair().asset(),
            side,
            &ask(None, Decimal::ONE, Decimal::ZERO),
        )
        .unwrap()
        .slope;
        let net = Net {
            sell,
            coin: (CAKE, 18),
            cash: (USDT, 18),
            direct: pools
                .iter()
                .map(|e| PoolIn {
                    entry: e.clone(),
                    gas,
                })
                .collect(),
            mids: vec![],
            price: if sell { rho } else { Decimal::ONE / rho },
        };
        let points = ["0.01", "1", "40", "700", "9000"].map(d);
        let tol = d("0.0001");
        let sign = if sell { Decimal::ONE } else { -Decimal::ONE };
        let price = net.price;
        let at = |x: &Decimal| {
            let want = sign * price * *x - gas;
            net.line(&p.ctx, *x, Decimal::ONE, want, tol)
                .expect("прямая")
        };
        let lines: Vec<_> = points.iter().map(at).collect();
        let mut n = 0;
        for x in points {
            for part in 0..=10u32 {
                let a = x * Decimal::from(part) / Decimal::TEN;
                let (mut sum, mut used, mut whole) = (Decimal::ZERO, 0u32, true);
                for (e, s) in pools.iter().zip([a, x - a]) {
                    if s.is_zero() {
                        continue;
                    }
                    used += 1;
                    let (tin, u) = (if sell { CAKE } else { USDT }, to_units(s, 18).unwrap());
                    match swap(&p.ctx, e, tin, sell, u) {
                        Ok(r) if r.complete => {
                            let v = if sell { r.amount_out } else { r.amount_in };
                            sum += to_decimal(v, 18).unwrap();
                        }
                        _ => whole = false,
                    }
                }
                if !whole {
                    continue;
                }
                n += 1;
                let got = if sell { sum } else { -sum } - gas * Decimal::from(used);
                for l in &lines {
                    let top = l.slope * x + l.add;
                    assert!(
                        got <= top + d("0.0000001"),
                        "{side:?} {x}/{part}: {got} > {top}"
                    );
                }
            }
        }
        assert!(n > 30, "разбиений мало: {n}");
    }
}
