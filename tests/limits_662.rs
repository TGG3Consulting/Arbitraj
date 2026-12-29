//! Файл: tests/limits_662.rs
//! Что проверяет: решение 662 — рыночная продажа не больше рыночного максимума биржи в монетах (в деньгах —
//! limits_money_662.rs), на записанных справочниках пар (tests/data/cex_samples_2026_11_04, cex_public_2026-12-24):
//! - максимум читается, SpotPairState его не несёт;
//! - количество меньше максимума — параметры рыночного ордера прежние; больше — максимум вниз до шага;
//! - предела нет — количество прежнее; MARKET_LOT_SIZE и флаги суммы Binance (составлено по формату filters.md);
//! - «проверка механизма»: после уменьшения ордер меньше минимума — количество прежнее; минимум считается по лучшему
//!   покупателю, а не по мусорному хвосту.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{limits_662_common,cex_public_common}, tests/common/lost_reply_619.rs, arb::venues.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod cex_public_common;
mod limits_662_common;

use std::collections::HashSet;

use arb::core::types::Side;
use arb::venues::market_cap::{self, Top};
use arb::venues::{binance, bybit, gate, htx};
use chrono::Utc;
use limits_662_common::*;
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Запись справочника по пути или имени.
fn read(path: &str) -> Value {
    serde_json::from_str(&cex_public_common::read(path).unwrap()).unwrap()
}

/// Лучшие цены (составлено: в записи справочника цен нет).
fn top(bid: &str, ask: &str) -> Top {
    Top { bid: Some(d(bid)), ask: Some(d(ask)) }
}

async fn env(test: &str, venue: &str, extra: &[(&'static str, Value)]) -> lost::Env {
    let mut list = vec![("venue.my_trades_limit", json!(100)), ("venue.order_time_in_force", json!("IOC"))];
    list.extend(extra.iter().cloned());
    lost::env(test, venue, &[], &list).await
}

/// CAKE 04.11.2026: maxMarketOrderQty 2 819, maxLimitOrderQty 8 457.
#[tokio::test]
async fn bybit_market_sale_is_cut_to_the_market_maximum() {
    let e = env("cap", "bybit", &[]).await;
    let c = bybit::ctx::Ctx::new(e.settings.clone(), e.vault.clone(), reqwest::Client::new(), e.journal.clone(), e.raw.clone());
    let data = read("tests/data/cex_samples_2026_11_04/bybit_instruments_spot.json");
    let map = bybit::symbols::parse_list(&data["result"], "USDT").unwrap();
    let lower = map.values().filter(|r| r.market_max_qty < r.max_qty).count();
    assert_eq!((map.len(), lower), (388, 386), "рыночный максимум ниже лимитного");
    let s = bybit::symbols::Symbols::default();
    s.load(map, Utc::now());
    assert_eq!(s.state(&arb::core::types::Pair::for_test_coin("CAKE")).unwrap().max_qty, Some(d("8457")), "ядру — прежний предел");
    let sell = |q: &str, t| bybit::market_sell::ready(&c, &s, &req("bybit", "CAKE", Side::Sell, q, "1.88"), t).unwrap();
    let live = top("1.8934", "1.8938");
    // Меньше предела — количество и тело прежние, с ценами из памяти и без них.
    for t in [live, Top::default()] {
        let p = sell("2819", t);
        assert_eq!((p.qty, p.body["qty"].as_str()), (d("2819"), Some("2819")));
    }
    for t in [live, Top::default()] {
        let p = sell("5000.5559", t);
        assert_eq!((p.qty, p.body["qty"].as_str()), (d("2819"), Some("2819")));
    }
}

/// ONE 24.12.2026: smmaxoa 8 028 323, лимитный максимум 250 000 000.
#[tokio::test]
async fn htx_market_sale_is_cut_to_smmaxoa() {
    let e = lost::env("cap", "htx", &[("htx.api_key", "k"), ("htx.api_secret", "s")], &[]).await;
    let c = crate::ctx_619!(htx, e);
    e.srv.on(
        "GET /v1/account/accounts?",
        Some((200, json!({"status": "ok", "data": [{"id": 1, "type": "spot", "subtype": "", "state": "working"}]}))),
    );
    let (map, _) = htx::symbols::parse_list(&read("htx_market_symbols.json")["data"], "USDT").unwrap();
    let on = || map.values().filter(|r| r.tradable());
    let lower = on().filter(|r| r.market_max_sell < r.max_sell).count();
    assert_eq!((on().count(), lower), (618, 370), "рыночный максимум ниже лимитного");
    let (s, spot) = (htx::symbols::Symbols::default(), htx::accounts::SpotId::default());
    s.load(map, Utc::now());
    assert_eq!(s.state(&arb::core::types::Pair::for_test_coin("ONE")).unwrap().max_qty, Some(d("250000000")), "ядру — прежний предел");
    for (ask, sent) in [("8000000", "8000000"), ("9000000.555", "8028323")] {
        let r = req("htx", "ONE", Side::Sell, ask, "0.002");
        let p = htx::market_sell::ready(&c, &s, &spot, &r, top("0.002", "0.0021")).await.unwrap();
        assert_eq!((p.qty, p.body["amount"].as_str()), (d(sent), Some(sent)));
    }
}

/// CAKE 24.12.2026: market_order_max_stock 133 654; у STRATO предел 0 — предела нет.
#[tokio::test]
async fn gate_market_sale_is_cut_to_max_stock() {
    let e = env("cap", "gate", &[("venue.order_history_limit", json!(100))]).await;
    let c = crate::ctx_619!(gate, e, taps);
    let map = gate::symbols::parse_list(&read("gate_currency_pairs.json"), "USDT", &HashSet::new(), Utc::now().timestamp()).unwrap();
    assert_eq!(map["STRATO"].market_max_qty, None);
    let s = gate::symbols::Symbols::default();
    s.load(map, Utc::now());
    assert_eq!(s.state(&arb::core::types::Pair::for_test_coin("CAKE")).unwrap().max_qty, None, "ядру предел не отдаётся");
    for (ask, sent) in [("133000", "133000"), ("200000.777", "133654")] {
        let r = req("gate", "CAKE", Side::Sell, ask, "1.9");
        let p = gate::market_sell::ready(&c, &s, &r, top("1.9", "1.91")).unwrap();
        assert_eq!((p.qty, p.body["amount"].as_str()), (d(sent), Some(sent)));
    }
}

/// Правила Binance (составлено по формату filters.md): MARKET_LOT_SIZE и флаги суммы.
#[tokio::test]
async fn binance_market_lot_size_and_notional_flags() {
    let e = lost::env("cap", "binance", &[], &binance_settings()).await;
    let c = crate::ctx_619!(binance, e, taps);
    let sell = |extra: Vec<Value>, edit: &dyn Fn(&mut Value), q: &str, worst: &str| {
        let mut info = far_info(extra);
        edit(&mut info["symbols"][0]["filters"][2]);
        let s = binance::symbols::Symbols::default();
        s.load(binance::symbols_parse::parse_list(&info, "USDT", &HashSet::from(["SPOT".to_string()])).unwrap(), Utc::now());
        binance::market_sell::ready(&c, &s, &req("binance", "FAR", Side::Sell, q, worst), top("0.5", "0.51")).map(|p| p.qty)
    };
    let lot = |max: &str, step: &str| vec![json!({"filterType": "MARKET_LOT_SIZE", "minQty": "0", "maxQty": max, "stepSize": step})];
    let same = |_: &mut Value| {};
    assert_eq!(sell(vec![], &same, "1000", "0.4").unwrap(), d("1000"), "фильтра нет");
    assert_eq!(sell(lot("0", "0"), &same, "1000", "0.4").unwrap(), d("1000"), "нули — правило выключено");
    assert_eq!(sell(lot("300", "0"), &same, "1000", "0.4").unwrap(), d("300"));
    assert_eq!(sell(lot("0", "25"), &same, "1010", "0.4").unwrap(), d("1000"), "кратность рыночному шагу");
    // В журнале — то правило, которое уменьшило ордер.
    let rule = |extra: Vec<Value>, q: &str| {
        let spot = HashSet::from(["SPOT".to_string()]);
        let map = binance::symbols_parse::parse_list(&far_info(extra), "USDT", &spot).unwrap();
        binance::market_sell::market_rule(&map["FAR"], d(q))
    };
    assert_eq!(rule(lot("300", "25"), "1010"), ("MARKET_LOT_SIZE.maxQty", Some(d("300"))));
    assert_eq!(rule(lot("5000", "25"), "1010"), ("MARKET_LOT_SIZE.stepSize", Some(d("25"))));
    // Минимум суммы 5 USDT: с флагом «да» — отказ до отправки, с «нет» — решает биржа.
    assert!(sell(vec![], &same, "10", "0.1").is_err());
    let off = |f: &mut Value| f["applyMinToMarket"] = json!(false);
    assert_eq!(sell(vec![], &off, "10", "0.1").unwrap(), d("10"));
}

/// Проверка механизма. О-3: худшая цена — мусорный хвост 0,1, минимум суммы 5, предел 30 монет. Настоящая сумма 30 × 1 = 30
/// проходит; сумма по хвосту 30 × 0,1 = 3 дала бы прежние 100 и отказ биржи.
#[test]
fn minimum_after_the_cut_is_checked_at_the_best_buyer() {
    let at = |price: &str| {
        let price = d(price);
        market_cap::cut(d("100"), Some(d("30")), Decimal::ONE, move |q| q * price >= d("5"))
    };
    assert_eq!(at("1"), d("30"));
    assert_eq!(at("0.1"), d("100"), "меньше минимума — прежнее количество, решает биржа");
}

/// Проверка механизма: предела нет, он не нарушен или шаг больше предела — то же количество.
#[test]
fn unknown_or_unbroken_limit_keeps_the_quantity() {
    for cap in [None, Some(d("0")), Some(d("-1")), Some(d("100")), Some(d("0.5"))] {
        assert_eq!(market_cap::cut(d("100"), cap, Decimal::ONE, |_| true), d("100"), "{cap:?}");
    }
    assert_eq!(market_cap::note("X", (d("100.7"), d("100")), Decimal::ONE, "max", None), None, "округление — не уменьшение");
    let n = market_cap::note("X", (d("100"), d("30")), Decimal::ONE, "max", Some(d("30"))).unwrap();
    assert!(n.contains("просили 100, отправлено 30") && n.contains("max = 30"), "{n}");
}
