//! Файл: tests/cex_price_bands_record.rs
//! Что проверяет: П5 (решения 392, 521) — единицы полей коридора цен на ЖИВЫХ публичных ответах бирж 24.12.2026
//! (tests/data/cex_public_*, tools/public_record/cex_public.py): у KuCoin priceLimitRate, Bitget sellLimitPriceRatio, Gate down_rate,
//! HTX msormlt — доля (0,05 = 5 %), HTX slmgt — множитель цены (0,9); разбор бота берёт их как есть, границы по формулам sell_band
//! лежат ниже цены; OKX /public/price-limit отдаёт готовые цены, и продажа ниже покупки. Сам отказ биржи по коридору — только
//! живой ордер, здесь его нет.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::{bitget, gate, htx, kucoin, okx}. Моков нет.

mod cex_public_common;

use std::collections::HashSet;

use rust_decimal::Decimal;
use serde_json::Value;

use arb::venues::{bitget, gate, htx, kucoin, okx};

fn json(name: &str) -> Value {
    serde_json::from_str(&cex_public_common::read(name).unwrap()).unwrap()
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Доля: больше нуля и меньше единицы. Ошибок нет (паника с именем биржи).
fn share(venue: &str, v: Option<Decimal>) -> Decimal {
    let v = v.unwrap_or_else(|| panic!("{venue}: поля нет"));
    assert!(v > Decimal::ZERO && v < Decimal::ONE, "{venue}: {v} — не доля");
    v
}

#[test]
fn rates_are_shares_of_one() {
    let (map, _) = kucoin::symbols::parse_list(&json("kucoin_symbols.json")["data"], "USDT").unwrap();
    assert_eq!(share("KuCoin", map["CAKE"].price_limit_rate), d("0.05"));

    let (map, _) = bitget::symbols::parse_list(&json("bitget_symbols.json")["data"], "USDT").unwrap();
    let rate = share("Bitget", map["CAKE"].sell_ratio);
    assert_eq!(rate, d("0.02"));
    assert_eq!(bitget::sell_band::band(d("100"), rate, "запись").limit_min, Some(d("98.00")));

    let map = gate::symbols::parse_list(&json("gate_currency_pairs.json"), "USDT", &HashSet::new(), 1_798_100_000).unwrap();
    let rate = share("Gate", map["CAKE"].down_rate);
    assert_eq!(rate, d("0.3"));
    assert_eq!(gate::sell_band::band(d("100"), rate, "запись").limit_min, Some(d("70.0")));
}

#[test]
fn htx_limit_is_a_factor_and_market_is_a_share() {
    let (map, _) = htx::symbols::parse_list(&json("htx_market_symbols.json")["data"], "USDT").unwrap();
    let r = &map["CAKE"];
    let last = htx::sell_band::last_price(&json("htx_trade_cakeusdt.json")["tick"]).unwrap();
    let (factor, rate) = (share("HTX slmgt", r.slmgt), share("HTX msormlt", r.msormlt));
    assert_eq!((factor, rate), (d("0.9"), d("0.1")));
    let band = htx::sell_band::band(last, r.slmgt, r.msormlt, "запись");
    // Обе границы — те же 10 % ниже последней сделки: множитель 0,9 и доля 0,1 — одно и то же правило в разных единицах.
    assert_eq!(band.limit_min, band.market_min);
    assert!(band.limit_min.unwrap() < last);
}

#[test]
fn okx_returns_prices() {
    let v = json("okx_price_limit_SOL.json");
    let band = okx::price_band::parse(&v["data"][0], "SOL-USDT").unwrap().expect("коридор действует");
    let (buy, sell) = (band.buy_max.unwrap(), band.sell_min.unwrap());
    assert!(sell < buy && buy < sell * d("1.05"), "покупка ≤ {buy}, продажа ≥ {sell}");
}
