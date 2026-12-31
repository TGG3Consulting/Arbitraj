//! Файл: tests/multicur_swap_quote_bench_770.rs
//! Что делает: решение 770 (WIRING 246), замер (вручную, --ignored --nocapture): сколько считается котировка обмена на кошельке — продажа токена за валюту сети по своим пулам —
//! на записи настоящих пулов (tests/data/routes_2026-10-29: шесть пулов CAKE/USDT, CAKE/WBNB, CAKE/BTCB, WBNB/USDT, BTCB/WBNB): p50, p95, p99 и наибольшее.
//! Записи пулов USDC/USDT в репозитории нет: монета — CAKE. Путь тот же (quote/routing.rs), пулов и промежуточных монет здесь больше, чем нужно стейблу.
//! Кто вызывает: человек или workflow. От чего зависит: tests/route_common, arb::venues::bsc_dex::quote.

mod route_common;

use std::time::Instant;

use alloy_primitives::U256;
use rust_decimal::Decimal;

use arb::core::types::{Asset, Side, TokenTaxes};
use arb::venues::bsc_dex::quote::{Quoting, routing};
use route_common::{CAKE, USDT, parts};

const QUOTES: usize = 2_000;

/// Продажа `qty` CAKE за USDT.
fn input(q: &Quoting, qty: i64) -> routing::Input {
    let zero = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    routing::Input {
        asset: Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) },
        side: Side::Sell,
        qty: Decimal::from(qty),
        coin: CAKE,
        usdt: USDT,
        taxes: zero,
        coin_dec: 18,
        usdt_dec: 18,
        entries: q.reg.by_pair(CAKE, USDT),
        mids: q.mids.active(&q.ctx).into_iter().map(|m| (m, 18)).collect(),
        gas: U256::from(1_000_000_000u64),
        usdt_ticker: "USDT".into(),
        smart: false,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "замер, запускается вручную: cargo test --release --test multicur_swap_quote_bench_770 -- --ignored --nocapture"]
async fn time_of_the_swap_quote() {
    let q = parts().await.quoting();
    for qty in [40, 400, 4_000] {
        let mut v = Vec::with_capacity(QUOTES);
        for _ in 0..QUOTES {
            let from = Instant::now();
            assert!(routing::run(q.clone(), input(&q, qty)).await.is_ok(), "маршрута нет");
            v.push(from.elapsed());
        }
        v.sort();
        let at = |p: usize| v[QUOTES * p / 100];
        eprintln!("770 замер: продажа {qty} CAKE, котировок {QUOTES}: p50 {:?}, p95 {:?}, p99 {:?}, наибольшая {:?}", at(50), at(95), at(99), v[QUOTES - 1]);
    }
}
