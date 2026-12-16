//! Файл: tests/symbols_quote_542.rs
//! Что делает: решение 542 на ЗАПИСАННЫХ ответах бирж, где в одной записи есть пары и к USDT, и к USDC: Gate
//! (/spot/currency_pairs 04.11), Bybit (instruments-info 04.11), KuCoin (/api/v2/symbols 04.11) —
//! tests/data/cex_samples_2026_11_04; Bitget (/api/v2/spot/public/symbols 03.12) — tests/data/bitget_symbols_v2_usdc.
//! Живой случай 16.12.2026: у Gate сменили USDT → USDC, справочник USDT жил до срока, подписка и REST шли на
//! несуществующие пары («INVALID_CURRENCY_PAIR: Invalid currency pair PUMPBTC_USDC»). Здесь:
//! 1) без смены — get отдаёт ровно правила записи (байт в байт, Debug), снимок подписки — пары USDT;
//! 2) смена на USDC — правил пар USDT нет (StaleData), в том числе у монеты, у которой есть и пара USDC;
//! 3) после перечитывания (load + метка — те же шаги, что в refresh) — правила пар USDC из записи; монеты без пары к
//!    USDC (PUMPBTC у Gate, CAKE у остальных) нет; снимок подписки (pairs.rs) — только символы пар к USDC.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/quote542_common, arb::venues::{gate, bybit, kucoin, bitget}. Моков нет.

mod quote542_common;

use std::collections::HashSet;

use chrono::Utc;
use serde_json::{Value, json};

use arb::core::types::Asset;
use arb::gateway::errors::ErrorCode;
use quote542_common as c;

/// Записанный ответ (JSON).
fn json_file(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("файл записи")).expect("JSON")
}

/// Монета подписки по тикеру (без сети и адреса: справочник пар ищет по тикеру).
fn asset(t: &str) -> Asset {
    Asset {
        ticker: t.to_string(),
        chain: None,
        contract: None,
    }
}

/// Шаги 1–3 шапки. Принимает: окружение, площадку, Ctx, модуль адаптера, справочники USDT и USDC из записи, монету с
/// парами к обеим валютам, монету только с парой к USDT.
macro_rules! switch_case {
    ($e:expr, $id:literal, $ctx:expr, $m:ident, $usdt:expr, $usdc:expr, $both:literal, $only:literal) => {{
        let (e, ctx, usdt, usdc) = ($e, $ctx, $usdt, $usdc);
        let rules = |r: &arb::venues::$m::symbols::SymbolRules| format!("{r:?}");
        assert!(usdt.contains_key($both) && usdc.contains_key($both) && usdt.contains_key($only));
        assert!(!usdc.contains_key($only), "{}: у {} нет пары к USDC в записи", $id, $only);
        c::set(e, $id, "venue.quote_asset", json!("USDT")).await;
        let s = arb::venues::$m::symbols::Symbols::default();
        s.load(usdt.clone(), Utc::now());
        s.quote.set("USDT");
        // 1) Без смены — правила записи байт в байт.
        for t in [$both, $only] {
            assert_eq!(rules(&s.get(&ctx, t).unwrap()), rules(&usdt[t]), "{}: {t}", $id);
        }
        // 2) Смена валюты — правил пар USDT нет ни у одной монеты.
        c::set(e, $id, "venue.quote_asset", json!("USDC")).await;
        for t in [$both, $only] {
            let err = s.get(&ctx, t).unwrap_err();
            assert_eq!(err.code, ErrorCode::StaleData, "{}: {t}: {}", $id, err.message);
        }
        // 3) Перечитали (шаги refresh: справочник, затем метка) — пары USDC из записи.
        s.load(usdc.clone(), Utc::now());
        s.quote.set("USDC");
        let got = s.get(&ctx, $both).unwrap();
        assert_eq!(rules(&got), rules(&usdc[$both]), $id);
        assert!(got.symbol.to_uppercase().ends_with("USDC"), "{}: {}", $id, got.symbol);
        assert_eq!(s.get(&ctx, $only).unwrap_err().code, ErrorCode::BadResponse, $id);
        s
    }};
}

#[tokio::test]
async fn gate_usdt_to_usdc_recorded() {
    let e = c::env("gate").await;
    let info = json_file("tests/data/cex_samples_2026_11_04/gate_spot_currency_pairs.json");
    let parse = |q| {
        arb::venues::gate::symbols::parse_list(&info, q, &HashSet::new(), 1_793_740_713).unwrap()
    };
    let (usdt, usdc) = (parse("USDT"), parse("USDC"));
    let s = switch_case!(&e, "gate", c::gate(&e), gate, usdt, usdc, "XRP", "PUMPBTC");
    // Подписка после смены — по справочнику новой валюты: XRP_USDC, PUMPBTC — «нет пары» (не PUMPBTC_USDC).
    let snap = arb::venues::gate::pairs::Snapshot::build(&s, &[asset("XRP"), asset("PUMPBTC")]);
    let books: Vec<&str> = snap.books.iter().map(|(_, s)| s.as_str()).collect();
    assert_eq!(books, vec!["XRP_USDC"]);
    assert_eq!(snap.missing, vec!["PUMPBTC".to_string()]);
}

#[tokio::test]
async fn bybit_usdt_to_usdc_recorded() {
    let e = c::env("bybit").await;
    let t = json_file("tests/data/cex_samples_2026_11_04/bybit_instruments_spot.json");
    let parse = |q| arb::venues::bybit::symbols::parse_list(&t["result"], q).unwrap();
    let (usdt, usdc) = (parse("USDT"), parse("USDC"));
    let s = switch_case!(&e, "bybit", c::bybit(&e), bybit, usdt, usdc, "AAVE", "CAKE");
    let snap = arb::venues::bybit::pairs::Snapshot::build(&s, &[asset("AAVE"), asset("CAKE")]);
    let books: Vec<&str> = snap.books.iter().map(|(_, s)| s.as_str()).collect();
    assert_eq!(books, vec!["AAVEUSDC"]);
    assert_eq!(snap.missing, vec!["CAKE".to_string()]);
}

#[tokio::test]
async fn kucoin_usdt_to_usdc_recorded() {
    let e = c::env("kucoin").await;
    let mut v = json_file("tests/data/cex_samples_2026_11_04/kucoin_symbols_v2.json");
    let data = v.as_object_mut().unwrap().remove("data").unwrap();
    let parse = |q| {
        arb::venues::kucoin::symbols::parse_list(&data, q)
            .unwrap()
            .0
    };
    let (usdt, usdc) = (parse("USDT"), parse("USDC"));
    let s = switch_case!(
        &e,
        "kucoin",
        c::kucoin(&e),
        kucoin,
        usdt,
        usdc,
        "ADA",
        "CAKE"
    );
    let snap = arb::venues::kucoin::pairs::Snapshot::build(&s, &[asset("ADA"), asset("CAKE")]);
    let books: Vec<&str> = snap.books.iter().map(|(_, s)| s.as_str()).collect();
    assert_eq!(books, vec!["ADA-USDC"]);
    assert_eq!(snap.missing, vec!["CAKE".to_string()]);
}

#[tokio::test]
async fn bitget_usdt_to_usdc_recorded() {
    let e = c::env("bitget").await;
    let v = json_file("tests/data/bitget_symbols_v2_usdc_2026-12-03.json");
    let parse = |q| {
        arb::venues::bitget::symbols::parse_list(&v["data"], q)
            .unwrap()
            .0
    };
    let (usdt, usdc) = (parse("USDT"), parse("USDC"));
    switch_case!(
        &e,
        "bitget",
        c::bitget(&e),
        bitget,
        usdt,
        usdc,
        "RENDER",
        "CAKE"
    );
}
