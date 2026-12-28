//! Файл: tests/mids_750_bench.rs
//! Что делает: решение 750, замер (вручную, --ignored --nocapture): p50, p95, p99 расчёта маршрута (классика + граф) на записи CAKE и
//! сборки доли через промежуточную перед сделкой на записи случая SPCXB. Вид записи пары — тот, что собирался и до решения 750, поэтому
//! файл годится для обеих сборок. Кто вызывает: .github/workflows/mids-bench.yml (до и после на одной машине).

mod mids_750_common;
mod route_common;

use std::time::{Duration, Instant};

use alloy_primitives::U256;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, Side, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::quote::{Quoting, routing};
use mids_750_common::deal::{built, cell};
use mids_750_common::{scene, zero};
use route_common::{CAKE, USDT};

const WARM: usize = 500;
const RUNS: usize = 10_000;

fn input(q: &Quoting, side: Side) -> routing::Input {
    routing::Input {
        asset: Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) },
        side,
        qty: Decimal::from(5_000),
        coin: CAKE,
        usdt: USDT,
        taxes: zero(),
        coin_dec: 18,
        usdt_dec: 18,
        entries: q.reg.by_pair(CAKE, USDT),
        mids: q.mids.active(&q.ctx).into_iter().map(|m| (m, 18)).collect(),
        gas: U256::from(50_000_000u64),
        usdt_ticker: "USDT".into(),
        smart: false,
    }
}

fn say(what: &str, mut v: Vec<Duration>) {
    v.drain(..WARM);
    v.sort_unstable();
    let at = |p: usize| v[v.len() * p / 1000];
    eprintln!("ЗАМЕР 750 | {what} | p50 {:?} | p95 {:?} | p99 {:?}", at(500), at(950), at(990));
}

#[tokio::test]
#[ignore = "замер вручную"]
async fn quote_and_build() {
    let p = route_common::parts().await;
    p.ctx.settings.set("dex.router_mode", Scope::Venue("bsc_dex".into()), Some(json!("graph")), "тест").await.unwrap();
    for m in p.mids.active(&p.ctx) {
        p.checks.set_coin(CoinCheck {
            venue: VenueId("bsc_dex".into()),
            asset: Asset { chain: None, ticker: m.ticker, contract: Some(m.address) },
            taxes: CheckState::Known(zero()),
            source: "тест".into(),
            checked_at: Some(Utc::now()),
            wait: None,
        });
    }
    let q = p.quoting();
    for side in [Side::Buy, Side::Sell] {
        let mut v = Vec::new();
        for _ in 0..WARM + RUNS {
            let from = Instant::now();
            assert!(routing::run(q.clone(), input(&q, side)).await.is_ok(), "маршрута нет");
            v.push(from.elapsed());
        }
        say(&format!("расчёт маршрута {side:?}"), v);
    }
    let p = scene(false).await;
    for name in ["покупка, одна доля", "продажа, две доли"] {
        let (c, mut v) = (cell(name), Vec::new());
        for _ in 0..WARM + RUNS {
            let from = Instant::now();
            assert!(built(&p, &c).await.is_ok(), "сборка");
            v.push(from.elapsed());
        }
        say(&format!("сборка: {name}"), v);
    }
}
