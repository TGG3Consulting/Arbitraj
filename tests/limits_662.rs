//! Файл: tests/limits_662.rs
//! Что проверяет: решение 662 — рыночная продажа не больше рыночного максимума биржи, на записанных справочниках пар
//! (tests/data/cex_samples_2026_11_04, cex_public_2026-12-24, bingx_2026-11-21, mexc_2026-11-02):
//! - максимум читается, SpotPairState его не несёт;
//! - количество меньше максимума — параметры рыночного ордера прежние; больше — максимум вниз до шага;
//! - предел в деньгах (BingX, OKX, MEXC, Bitget): нарушен уже по лучшему покупателю — предел ÷ лучший продавец; широкий спред, неизвестный
//!   предел (−1) или нет цены — количество прежнее;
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
use arb::venues::{binance, bingx, bitget, bybit, gate, htx, mexc, okx};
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
    assert_eq!(s.state("CAKE").unwrap().max_qty, Some(d("8457")), "ядру — прежний предел");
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
    assert_eq!(s.state("ONE").unwrap().max_qty, Some(d("250000000")), "ядру — прежний предел");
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
    assert_eq!(s.state("CAKE").unwrap().max_qty, None, "ядру предел не отдаётся");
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

/// Записанные покупатели DEOD (tests/data/deod_2026-12-23), кадр 66 — стакан №67.
fn deod_bids() -> Vec<arb::core::types::PriceLevel> {
    let text = std::fs::read_to_string("tests/data/deod_2026-12-23/bingx_bids.jsonl").unwrap();
    let frame: Value = text.lines().map(|l| serde_json::from_str(l).unwrap()).find(|v: &Value| v["i"] == 66).unwrap();
    let level = |b: &Value| arb::core::types::PriceLevel { price: d(b[0].as_str().unwrap()), qty: d(b[1].as_str().unwrap()) };
    frame["bids"].as_array().unwrap().iter().map(level).collect()
}

/// BingX: записанный справочник 21.11.2026 — предел, −1 «неизвестно»; DEOD-528 — на составленной паре.
#[tokio::test]
async fn bingx_market_sale_is_cut_by_money_at_memory_prices() {
    let e = env("cap", "bingx", &[]).await;
    let c = crate::ctx_619!(bingx, e, taps);
    let data = read("tests/data/bingx_2026-11-21/symbols.json");
    let map = bingx::symbols::parse_list(data.get("data").unwrap_or(&data), "USDT").unwrap();
    assert_eq!((map["ACU"].market_max_notional, map["AVIVE"].market_max_notional), (Some(d("3287")), None));
    let s = bingx::symbols::Symbols::default();
    s.load(map, Utc::now());
    // ACU: предел 3 287 ÷ продавец 101 (цены составлены) = 32,54; параметр запроса — то же число.
    let p = bingx::market_sell::ready(&c, &s, &req("bingx", "ACU", Side::Sell, "200", "0.5"), top("100", "101")).unwrap();
    assert_eq!(p.qty, d("32.54"));
    assert!(p.params.contains(&("quantity", "32.54".into())), "{:?}", p.params);
    // Пара DEOD составлена: строки DEOD в записях справочника нет; 1 308 — из текста отказа (86 479,33 × 0,015125).
    let deod = json!({"symbols": [{"symbol": "DEOD-USDT", "tickSize": 0.000001, "stepSize": 0.01, "minNotional": 1, "maxNotional": 1308,
        "maxMarketNotional": 1308, "status": 1, "apiStateBuy": true, "apiStateSell": true}]});
    s.load(bingx::symbols::parse_list(&deod, "USDT").unwrap(), Utc::now());
    let sell = |q: &str, t| bingx::market_sell::ready(&c, &s, &req("bingx", "DEOD", Side::Sell, q, "0.000126"), t).unwrap().qty;
    let bids = deod_bids();
    let live = Top { bid: Some(d("0.015096")), ask: Some(d("0.015125")) };
    let sent = sell("113561.86", live);
    assert_eq!(sent, d("86479.33"), "то же число, что в отказе биржи");
    let (filled, money) = arb::gateway::frozen::walk(&bids, sent);
    assert_eq!((filled, money.round_dp(2)), (sent, d("1081.76")), "по записанному стакану");
    // Б-1: сумма по лучшему покупателю в пределе (60 000 × 0,015 = 900) — широкий спред ордер не режет.
    assert_eq!(sell("60000", top("0.015", "0.030")), d("60000"));
    // Нет любой из двух цен — количество прежнее.
    for t in [Top::default(), Top { ask: None, ..live }, Top { bid: None, ..live }] {
        assert_eq!(sell("113561.86", t), d("113561.86"));
    }
}

/// OKX 24.12.2026: 503 пары к USDT, maxMktAmt от 1 000 до 1 000 000; DOOD — 1 400.
#[tokio::test]
async fn okx_market_sale_is_cut_by_the_usd_limit() {
    let e = env("cap", "okx", &[("venue.order_type", json!("ioc"))]).await;
    let c = crate::ctx_619!(okx, e);
    let data = read("okx_instruments_spot.json");
    let (map, _) = okx::symbols::parse_list(&data["data"], "USDT").unwrap();
    let mut caps: Vec<_> = map.values().map(|r| r.market_max_value.unwrap()).collect();
    caps.sort();
    assert_eq!((caps.len(), caps[0], caps[caps.len() / 2]), (503, d("1000"), d("3100")), "пар, наименьший, медиана");
    // Валюта пары не USDT и не USDC — предел неизвестен; у USDC предел в USDT (maxMktSz) не действует (составлено из записи).
    let mut row = data["data"].as_array().unwrap().iter().find(|r| r["instId"] == "DOOD-USDT").unwrap().clone();
    let cap = |row: &Value| okx::symbols_parse::parse(row).unwrap().1.market_max_value;
    row["maxMktSz"] = json!("1200");
    assert_eq!(cap(&row), Some(d("1200")));
    row["quoteCcy"] = json!("USDC");
    assert_eq!(cap(&row), Some(d("1400")));
    row["quoteCcy"] = json!("EUR");
    assert_eq!(cap(&row), None);
    let s = okx::symbols::Symbols::default();
    s.load(map, Utc::now());
    // Цены составлены. 300 000 × 0,004 = 1 200 — в пределе; 400 000 × 0,004 = 1 600 — больше: 1 400 ÷ 0,0041.
    let live = top("0.004", "0.0041");
    for (ask, sent) in [("300000", "300000"), ("400000", "341463.4")] {
        let p = okx::market_sell::ready(&c, &s, &req("okx", "DOOD", Side::Sell, ask, "0.003"), live).unwrap();
        assert_eq!((p.qty, p.body["sz"].as_str()), (d(sent), Some(sent)));
    }
}

/// MEXC 02.11.2026: maxQuoteAmountMarket CAKE 200 000 (maxQuoteAmount 2 000 000). Цены составлены.
#[tokio::test]
async fn mexc_market_sale_is_cut_by_money() {
    let e = env("cap", "mexc", &[]).await;
    let c = crate::ctx_619!(mexc, e, taps);
    let own: HashSet<String> = ["CAKEUSDT", "ATOMUSDT", "UAIUSDT"].map(String::from).into();
    let map = mexc::symbols::parse_list(&read("tests/data/mexc_2026-11-02/exchange_info.json"), "USDT", &own).unwrap();
    let caps = ["CAKE", "ATOM", "UAI"].map(|t| map[t].market_max_notional.unwrap());
    assert_eq!(caps, [d("200000"), d("600000"), d("100000")]);
    let s = mexc::symbols::Symbols::default();
    s.load(map, Utc::now());
    assert_eq!(s.state("CAKE", None).unwrap().max_notional, Some(d("2000000")), "ядру — прежний предел");
    for (ask, sent) in [("99000", "99000"), ("150000", "80000")] {
        let p = mexc::market_sell::ready(&c, &s, &req("mexc", "CAKE", Side::Sell, ask, "2"), top("2", "2.5")).unwrap();
        assert_eq!(p.qty, d(sent));
        assert!(p.params.contains(&("quantity", sent.into())), "{:?}", p.params);
    }
}

/// Bitget 24.12.2026: maxMarketOrderValue CAKE 1 000 000; предел — в USDT, у пары к USDC (составлена из записи) его нет.
#[tokio::test]
async fn bitget_market_sale_is_cut_by_money() {
    let e = env("cap", "bitget", &[]).await;
    let c = crate::ctx_619!(bitget, e);
    let data = read("bitget_symbols.json");
    let mut row = data["data"].as_array().unwrap().iter().find(|r| r["symbol"] == "CAKEUSDT").unwrap().clone();
    let rules = bitget::symbols_parse::parse(&row).unwrap();
    assert_eq!(rules.market_max_notional, Some(d("1000000")));
    row["quoteCoin"] = json!("USDC");
    assert_eq!(bitget::symbols_parse::parse(&row).unwrap().market_max_notional, None);
    let s = bitget::symbols::Symbols::default();
    s.load([("CAKE".to_string(), rules)].into(), Utc::now());
    assert_eq!(s.state("CAKE").unwrap().max_notional, None, "ядру предел не отдаётся");
    for (ask, sent) in [("499000", "499000"), ("600000", "400000")] {
        let p = bitget::market_sell::ready(&c, &s, &req("bitget", "CAKE", Side::Sell, ask, "2"), top("2", "2.5")).unwrap();
        assert_eq!((p.qty, p.body["size"].as_str()), (d(sent), Some(sent)));
    }
}
