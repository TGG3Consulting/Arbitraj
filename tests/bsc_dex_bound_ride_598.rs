//! Файл: tests/bsc_dex_bound_ride_598.rs
//! Что проверяет: решение 598 (Г1) — почему при идущей докупке отсев по границе у стороны продажи на DEX не действует:
//! на записанных пулах CAKE (routes_2026-10-29) НАСТОЯЩАЯ разность двух котировок графа (ride_quote.rs marginal —
//! та же функция, что у живой котировки докупки) бывает больше ρ·s, хотя сама котировка ρ не превышает.
//! Причина — жадный сплит (quote/graph_split.rs): на объёме идущих монет S₀ второй путь ещё не открыт (газ), на S₀ + s
//! открыт. Случай критика t159: шаг сплита 5 %, S₀ = 309,05 и s = 9,67 CAKE; рядом — сетка S₀ с шагом 1 %.
//! Цена газа — параметр сценария (в записи её нет).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::ride_quote (marginal), arb::venues::bsc_dex::quote::{bound, graph_route}, route_common.

mod route_common;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::ride_quote::marginal;
use arb::core::types::{Asset, Quote, Side, TokenTaxes};
use arb::gateway::rate_bound::RateBound;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::quote::bound::bound_now;
use arb::venues::bsc_dex::quote::graph_route;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;

use route_common::{CAKE, USDT, WBNB};

/// Цена газа сценария, wei.
const GAS: u64 = 200_000_000;

#[tokio::test]
async fn ride_difference_beats_rate_bound_on_recorded_pools() {
    let p = route_common::parts().await;
    let d = |s: &str| s.parse::<Decimal>().unwrap();
    for (n, v) in [
        ("dex.router_mode", json!("graph")),
        ("dex.route_max_hops", json!(2)),
        ("dex.route_gas_aware", json!(true)),
        ("dex.native_wrapped", json!(WBNB.to_string())),
        ("smart.split_step_pct", json!(5)),
        ("smart.max_splits", json!(3)),
    ] {
        let at = Scope::Venue("bsc_dex".into());
        p.ctx.settings.set(n, at, Some(v), "тест").await.unwrap();
    }
    let cake = Asset {
        chain: None,
        ticker: "CAKE".into(),
        contract: Some(CAKE),
    };
    let rho = match bound_now(&p, &cake, Side::Sell) {
        RateBound::Bound(b) => b.rho,
        RateBound::NotApplicable { class, why } => panic!("{class}: {why}"),
    };
    let q = p.quoting();
    let taxes = TokenTaxes {
        buy_pct: Decimal::ZERO,
        sell_pct: Decimal::ZERO,
        transfer_pct: Decimal::ZERO,
    };
    let names = Names {
        usdt: (USDT, "USDT"),
        coin: (CAKE, "CAKE"),
        mids: &q.mids,
        gas: "BNB",
    };
    let v = Via {
        q: &q,
        coin: CAKE,
        usdt: USDT,
        side: Side::Sell,
        taxes: &taxes,
        coin_dec: 18,
        usdt_dec: 18,
    };
    let mut cases = vec![(d("309.05393057196426"), d("9.671650080081378"))];
    let mut s0 = d("250");
    while s0 < d("400") {
        cases.extend([d("2"), d("10")].map(|s| (s0.round_dp(6), s)));
        s0 *= d("1.01");
    }
    let (mut over, mut most) = (0, Decimal::ZERO);
    for (s0, s) in &cases {
        let mut got: Vec<Quote> = Vec::new();
        for qty in [*s0, *s0 + *s] {
            let x = graph_route::quote(&v, &names, &cake, qty, U256::from(GAS)).await;
            let x = x.expect("котировка графа на записи");
            assert!(x.avg_price <= rho, "сама котировка {qty} выше ρ {rho}");
            got.push(x);
        }
        let m = marginal(&got[1], &got[0], *s, *s0);
        let e = m.avg_price * m.fillable_qty - rho * *s;
        over += usize::from(e > Decimal::ZERO);
        most = most.max(e);
    }
    println!(
        "случаев {}, разность выше ρ·s: {over}, наибольшее {most} USDT",
        cases.len()
    );
    assert!(
        over > 0,
        "разность нигде не выше ρ·s — причина класса «ride» не подтверждена"
    );
}
