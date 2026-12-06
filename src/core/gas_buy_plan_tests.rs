//! Файл: core/gas_buy_plan_tests.rs
//! Что делает: тесты чистых частей плана «Купить газ» (core/gas_buy_plan.rs) на записанных ответах BingX:
//! стакан BNB-USDT (tests/data/bingx_minqty_2026-11-15/book_ticker_BNB-USDT.json: ask 598.53 × 0.212) и правила пары
//! (symbols_BNB-USDT.json: stepSize 0.001, minNotional 1); сеть BEP20 BNB (tests/data/native_2026-10-25/
//! bingx_bnb_getall_2026-10-24.json: withdrawFee 0.0005, withdrawMin 0.005, withdrawPrecision 8).
//! Кто вызывает: cargo test.
//! От чего зависит: core/gas_buy_plan.rs.

use rust_decimal::Decimal;
use std::str::FromStr;

use super::*;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn asks() -> Vec<PriceLevel> {
    vec![PriceLevel {
        price: d("598.53"),
        qty: d("0.212"),
    }]
}

#[test]
fn size_by_budget_and_depth() {
    // 5 USDT / 598.53 = 0.00835… → вниз до шага 0.001.
    assert_eq!(
        size(&asks(), d("5"), d("0.001")),
        Some((d("0.008"), d("598.53")))
    );
    // 200 USDT больше глубины уровня — только 0.212.
    assert_eq!(
        size(&asks(), d("200"), d("0.001")),
        Some((d("0.212"), d("598.53")))
    );
    // Меньше шага — нечего купить.
    assert_eq!(size(&asks(), d("0.5"), d("0.001")), None);
}

#[test]
fn arrival_vs_withdraw_min() {
    // 0.008 BNB − 0.0005 комиссии = 0.0075 ≥ минимума 0.005.
    assert_eq!(
        arrival(d("0.008"), d("0.0005"), d("0.005")),
        Ok(d("0.0075"))
    );
    // 0.004 < минимума 0.005 — отказ, придёт 0.0035.
    assert_eq!(
        arrival(d("0.004"), d("0.0005"), d("0.005")),
        Err(d("0.0035"))
    );
}
