//! Файл: core/ticker_unit_tests.rs
//! Что делает: тесты решения 561 (единица тикера биржи) на записанных данных:
//! - сигнал инцидента 22:30:00.381 из журнала бота core.candidate (покупка 1 227 896,38 FLOKI на bsc_dex по 0,000014;
//!   стакан Phemex 0,013722 USDT за единицу 1000FLOKI) — числа из записи журнала (разбор судьи, Р12), константами;
//! - Phemex /public/products 15.12 (tests/data/floki_phemex_2026-12-15) — тикеры биржи для признака «цифры + символ»;
//! - Binance capital/config/getall (tests/data/binance_wallet_denomination) — объявление единицы 1MBABYDOGE для порядка
//!   API → владелец.
//!
//! Проверка механизма (без ядра): степень расхождения, подсказка числа, правило В1, разбор venue.ticker_units, pick.
//! Путь сигнала на ядре (что compare действительно вызывает проверку) — сторож по исходникам tests/core_ticker_unit_561.rs.
//! Кто вызывает: cargo test. От чего зависит: ticker_unit.rs, ticker_unit_check.rs, settlement_unit.rs (pick),
//! settings/ticker_units.rs, unit_ratio.rs.

use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::*;
use crate::core::settlement_unit::{UnitRatio, pick};
use crate::core::ticker_unit::{after_digits, digit_twin};
use crate::settings::ticker_units::{parse_line, validate};

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Журнал бота core.candidate 22:30:00.381: цена покупки FLOKI на bsc_dex и стакан Phemex 1000FLOKI.
const BUY_DEX: &str = "0.000014";
const BOOK_PHEMEX: &str = "0.013722";
const QTY_TOKENS: &str = "1227896.38";

#[test]
fn incident_signal_without_unit_is_refused_by_three_orders() {
    // Единица 1: цена продажи за «токен» = цена за единицу тикера — отношение 980,1 → ~10^3.
    let r = d(BOOK_PHEMEX) / d(BUY_DEX);
    assert_eq!(power_of_ten(r), Some(3));
    // Виновник — площадка продажи: подсказка 1000 токенов в единице тикера.
    assert_eq!(hint(3, Side::Sell), d("1000"));
    // Виновник на стороне покупки (обратное направление phemex → DEX): то же число.
    assert_eq!(power_of_ten(d(BUY_DEX) / d(BOOK_PHEMEX)), Some(-3));
    assert_eq!(hint(-3, Side::Buy), d("1000"));
}

#[test]
fn incident_signal_with_owner_number_has_no_profit() {
    // venue.ticker_units [phemex] = 1000FLOKI=1000 → per_raw 0,001.
    let (ticker, per_raw) = parse_line("1000floki = 1000").unwrap();
    assert_eq!((ticker.as_str(), per_raw), ("1000FLOKI", d("0.001")));
    let units = UnitRatio { buy_per_raw: Decimal::ONE, sell_per_raw: per_raw, raw_decimals: None };
    // Продаём 1 227,89638 единиц тикера, выручка ≈ 16,849 USDT против покупки ≈ 17,19 USDT — прибыли нет.
    let sold = units.to_sell(d(QTY_TOKENS)).unwrap();
    assert_eq!(sold, d("1227.89638"));
    let proceeds = sold * d(BOOK_PHEMEX);
    let spent = d(QTY_TOKENS) * d(BUY_DEX);
    assert!(proceeds < spent, "{proceeds} >= {spent}");
    // Цена продажи за токен 0,000013722 < 0,000014: цены согласованы (k = 0) — проверка не мешает, спред отрицательный.
    let sell = units.to_sell(d(BOOK_PHEMEX)).unwrap();
    assert_eq!(sell, d("0.000013722"));
    assert_eq!(power_of_ten(sell / d(BUY_DEX)), Some(0));
}

#[test]
fn band_is_rounding_to_nearest_power_of_ten() {
    // √10 ≈ 3,1623: 3,16 — ещё 10^0, 3,17 — уже 10^1; снизу 1/√10 ≈ 0,3162.
    assert_eq!(power_of_ten(d("3.16")), Some(0));
    assert_eq!(power_of_ten(d("3.17")), Some(1));
    assert_eq!(power_of_ten(d("0.317")), Some(0));
    assert_eq!(power_of_ten(d("0.316")), Some(-1));
    assert_eq!(power_of_ten(d("1000000")), Some(6));
    assert_eq!(power_of_ten(Decimal::ZERO), None);
    // Предел Decimal: огромное отношение не зацикливается и не паникует.
    assert!(power_of_ten(Decimal::MAX).is_some_and(|k| k >= 28));
}

#[test]
fn phemex_digit_tickers_are_flagged_only_against_their_symbol() {
    let row: Value = serde_json::from_str(include_str!(
        "../../tests/data/floki_phemex_2026-12-15/v_public_products_extract.json"
    ))
    .unwrap();
    let tickers: Vec<String> = row["currencies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["currency"].as_str().unwrap().to_string())
        .collect();
    for t in &tickers {
        let rest = after_digits(t);
        // GMTT — переименованный тикер без цифр: признака нет (изменение владельца В1).
        assert_eq!(rest.is_some(), t != "GMTT", "{t}");
        if let Some(rest) = rest {
            // Показное имя / тикер другой биржи = остаток после цифр → признак; символ узла = остаток → признак.
            assert!(digit_twin(t, None, &[rest.to_string()]), "{t}");
            assert!(digit_twin(t, Some(rest.to_lowercase().as_str()), &[]), "{t}");
            // Символ токена равен тикеру биржи целиком — единица подтверждена символом.
            assert!(!digit_twin(t, Some(t.as_str()), &[rest.to_string()]), "{t}");
        }
    }
    // FLOKI: показное имя монеты бота «FLOKI» (журнал карантина 15.12) — признак до чтения символа.
    assert!(digit_twin("1000FLOKI", None, &["FLOKI".into()]));
    // Переименованные тикеры описи (раздел 5 судьи) — как до решения 561.
    assert!(!digit_twin("GMTT", None, &["GOMINING".into()]));
    assert!(!digit_twin("BTC", Some("BTCB"), &["BTCB".into()]));
    // Символ токена «$BANANA», на бирже 1000BANANA, на других площадках BANANA — признак по тикеру другой площадки.
    assert!(digit_twin("1000BANANA", Some("$BANANA"), &["BANANA".into()]));
    assert!(!digit_twin("1000BANANA", Some("$BANANA"), &["$BANANA".into()]));
    // Binance 1MBABYDOGE: «1» + «MBABYDOGE» ≠ BABYDOGE — признака нет (единицу объявляет API).
    assert!(!digit_twin("1MBABYDOGE", None, &["BABYDOGE".into()]));
}

#[test]
fn owner_value_is_checked_on_write() {
    let ok = validate(&json!(["1000FLOKI=1000", " 1000000pit = 1000000.00 ", ""])).unwrap();
    assert_eq!(ok, json!(["1000FLOKI=1000", "1000000PIT=1000000"]));
    // 1/3 — не точная десятичная: три единицы не дадут целый токен.
    assert!(validate(&json!(["X=3"])).is_err());
    assert!(validate(&json!(["1000FLOKI=1000", "1000floki=1000"])).is_err());
    assert!(validate(&json!(["1000FLOKI=0"])).is_err());
    assert!(validate(&json!(["1000FLOKI"])).is_err());
}

#[test]
fn api_is_stronger_than_owner_and_owner_closes_withdrawal() {
    let rows: Value = serde_json::from_str(include_str!(
        "../../tests/data/binance_wallet_denomination/getall.json"
    ))
    .unwrap();
    let denomination = rows[0]["networkList"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["network"] == "BSC")
        .and_then(|n| n["denomination"].as_u64())
        .unwrap();
    assert_eq!(rows[0]["coin"], "1MBABYDOGE");
    let api = Decimal::ONE / Decimal::from(denomination);
    let v = VenueId("binance".into());
    let (_, same) = parse_line(&format!("1MBABYDOGE={denomination}")).unwrap();
    let (_, other) = parse_line("1MBABYDOGE=1000").unwrap();
    assert_eq!(pick(&v, false, Some(api), Some(same)), Ok(Some(api)));
    assert!(pick(&v, false, Some(api), Some(other)).is_err());
    assert_eq!(pick(&v, true, Some(api), None), Ok(Some(api)));
    // Без объявления API: число владельца ≠ 1 закрывает вывод, продажа открыта; «=1» вывод не закрывает.
    let phemex = VenueId("phemex".into());
    let (_, floki) = parse_line("1000FLOKI=1000").unwrap();
    assert!(pick(&phemex, true, None, Some(floki)).is_err());
    assert_eq!(pick(&phemex, false, None, Some(floki)), Ok(Some(floki)));
    assert_eq!(pick(&phemex, true, None, Some(Decimal::ONE)), Ok(Some(Decimal::ONE)));
    // Ни API, ни владельца — прежнее поведение.
    assert_eq!(pick(&phemex, true, None, None), Ok(None));
}
