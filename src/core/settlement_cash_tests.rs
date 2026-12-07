//! Файл: core/settlement_cash_tests.rs
//! Что делает: живой дефект 30.11.2026, сделка 20261130124614370TOSHI (base_dex → bingx, нога Fund): покупка USDC за
//! USDT IOC, 268.580 по 1.0011, предел этапа 268.875438; BingX ответил cummulativeQuoteQty "268.87543800000003"
//! (шум float), комиссий нет. Проверки settlement_cash::cash:
//! - сумма в точности пары (gateway/pair_amount.rs, единица справочника BingX USDC-USDT 1e-8) — конверсия принята:
//!   списано 268.875438, получено 268.58, остаток 0 (раньше — «дебет превысил средства», сделка висела);
//! - та же сумма с шумом (если бы единицы пары не было) и настоящее превышение (комиссия в USDT сверх предела) —
//!   ошибка OVER: исполненная конверсия сразу в «Ручное управление» (settlement_run.rs follow), не в вечное ожидание.
//!
//! Справочник: живой ответ BingX tests/data/bingx_2026-11-21/symbols.json (USDC-USDT tickSize 1e-05, stepSize 0.001).
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (mandate, dec), settlement_cash.rs, gateway/pair_amount.rs.
use super::settlement_cash::{OVER, cash, over};
use super::settlement_close_tests::{dec, mandate};
use super::settlement_market::Market;
use super::types::{Fee, Side, TradeRequest, TradeResult, TradeStatus};
use crate::gateway::settlement_intent::SpotFill;
use rust_decimal::Decimal;

/// Шаг цены и шаг количества пары USDC-USDT из живого справочника BingX.
fn bingx_usdc_unit() -> Option<Decimal> {
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/data/bingx_2026-11-21/symbols.json"
    ))
    .unwrap();
    let pair = v["data"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["symbol"] == "USDC-USDT")
        .unwrap();
    let num = |k: &str| {
        let t = pair[k].to_string();
        Decimal::from_scientific(&t)
            .or_else(|_| t.parse::<Decimal>())
            .unwrap()
    };
    crate::gateway::pair_amount::unit(&[num("tickSize")], &[num("stepSize")])
}

/// Итог покупки расчётного актива так, как его отдаёт адаптер BingX (order_state::result) по сделке TOSHI.
fn toshi(m: &Market, gross: &str, fees: Vec<Fee>) -> SpotFill {
    SpotFill {
        trade: TradeResult {
            request: TradeRequest {
                venue: m.cex.clone(),
                asset: m.asset.clone(),
                side: Side::Buy,
                qty: dec("268.580"),
                worst_price: dec("1.0011"),
                deal_id: "20261130124614370TOSHI".into(),
                route: None,
                exit_position: false,
                remeasure: None,
            },
            status: TradeStatus::Filled,
            filled_qty: dec("268.58"),
            avg_price: dec(gross) / dec("268.58"),
            fees,
            venue_ref: "1735963671248581120".into(),
            chain: None,
            finished_at: chrono::Utc::now(),
            executor: None,
        },
        gross_quote: dec(gross),
    }
}

#[test]
fn toshi_noise_in_pair_precision_is_accepted() {
    let m = mandate().market;
    let budget = dec("268.58") * dec("1.0011");
    let unit = bingx_usdc_unit();
    assert_eq!(unit, Some(dec("0.00000001")));
    let mut f = toshi(&m, "268.87543800000003", vec![]);
    f.gross_quote = crate::gateway::pair_amount::to_unit(f.gross_quote, unit);
    let c = cash(&m, &f, budget).unwrap();
    assert_eq!(
        (c.debit, c.credit, c.unspent),
        (dec("268.875438"), dec("268.58"), Decimal::ZERO)
    );
}

#[test]
fn excess_of_filled_conversion_goes_to_manual() {
    let m = mandate().market;
    let budget = dec("268.58") * dec("1.0011");
    // Сумма с шумом (единицы пары нет) — ордер исполнен, превышение: OVER, а не «исход неизвестен».
    let e = cash(&m, &toshi(&m, "268.87543800000003", vec![]), budget).unwrap_err();
    assert!(over(&e) && e.starts_with(OVER), "{e}");
    assert!(e.contains("1735963671248581120"), "{e}");
    // Настоящее превышение: комиссия в валюте учёта сверх предела этапа.
    let fee = Fee::single(dec("0.27"), m.quote.clone());
    let e = cash(&m, &toshi(&m, "268.875438", fee), budget).unwrap_err();
    assert!(over(&e), "{e}");
    assert!(!over("Недостаточно глубины спотовой конверсии"));
}
