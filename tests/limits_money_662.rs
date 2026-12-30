//! Файл: tests/limits_money_662.rs
//! Что проверяет: решение 662 — рыночная продажа не больше предела биржи В ДЕНЬГАХ (BingX, OKX, MEXC, Bitget), на записанных
//! справочниках пар (tests/data/bingx_2026-11-21, cex_public_2026-12-24, mexc_2026-11-02): предел нарушен уже по лучшему
//! покупателю — количество = предел ÷ лучший продавец; широкий спред, неизвестный предел или нет цены — прежнее; ядру
//! (SpotPairState) предел не отдаётся. DEOD-528 — на записанных покупателях; лучшие цены и пара DEOD составлены.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{limits_662_common,cex_public_common}, tests/common/lost_reply_619.rs, arb::venues.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod cex_public_common;
mod limits_662_common;

use std::collections::HashSet;

use arb::core::types::Side;
use arb::venues::market_cap::Top;
use arb::venues::{bingx, bitget, mexc, okx};
use chrono::Utc;
use limits_662_common::*;
use serde_json::{Value, json};

/// Запись справочника по пути или имени.
fn read(path: &str) -> Value {
    serde_json::from_str(&cex_public_common::read(path).unwrap()).unwrap()
}

/// Лучшие цены (составлено: в записи справочника цен нет).
fn top(bid: &str, ask: &str) -> Top {
    Top { bid: Some(d(bid)), ask: Some(d(ask)) }
}

async fn env(venue: &str, extra: &[(&'static str, Value)]) -> lost::Env {
    let mut list = vec![("venue.my_trades_limit", json!(100)), ("venue.order_time_in_force", json!("IOC"))];
    list.extend(extra.iter().cloned());
    lost::env("money", venue, &[], &list).await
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
    let e = env("bingx", &[]).await;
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
    let e = env("okx", &[("venue.order_type", json!("ioc"))]).await;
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
    let e = env("mexc", &[]).await;
    let c = crate::ctx_619!(mexc, e, taps);
    let own: HashSet<String> = ["CAKEUSDT", "ATOMUSDT", "UAIUSDT"].map(String::from).into();
    let map = mexc::symbols::parse_list(&read("tests/data/mexc_2026-11-02/exchange_info.json"), "USDT", &own).unwrap();
    let caps = ["CAKE", "ATOM", "UAI"].map(|t| map[t].market_max_notional.unwrap());
    assert_eq!(caps, [d("200000"), d("600000"), d("100000")]);
    let s = mexc::symbols::Symbols::default();
    s.load(map, Utc::now());
    assert_eq!(s.state(&arb::core::types::Pair::for_test_coin("CAKE"), None).unwrap().max_notional, Some(d("2000000")), "ядру — прежний предел");
    for (ask, sent) in [("99000", "99000"), ("150000", "80000")] {
        let p = mexc::market_sell::ready(&c, &s, &req("mexc", "CAKE", Side::Sell, ask, "2"), top("2", "2.5")).unwrap();
        assert_eq!(p.qty, d(sent));
        assert!(p.params.contains(&("quantity", sent.into())), "{:?}", p.params);
    }
}

/// Bitget 24.12.2026: maxMarketOrderValue CAKE 1 000 000; предел — в USDT, у пары к USDC (составлена из записи) его нет.
#[tokio::test]
async fn bitget_market_sale_is_cut_by_money() {
    let e = env("bitget", &[("venue.order_time_in_force", json!("ioc"))]).await;
    let c = crate::ctx_619!(bitget, e);
    let data = read("bitget_symbols.json");
    let mut row = data["data"].as_array().unwrap().iter().find(|r| r["symbol"] == "CAKEUSDT").unwrap().clone();
    let rules = bitget::symbols_parse::parse(&row).unwrap();
    assert_eq!(rules.market_max_notional, Some(d("1000000")));
    row["quoteCoin"] = json!("USDC");
    assert_eq!(bitget::symbols_parse::parse(&row).unwrap().market_max_notional, None);
    let s = bitget::symbols::Symbols::default();
    s.load([("CAKE".to_string(), rules)].into(), Utc::now());
    assert_eq!(s.state(&arb::core::types::Pair::for_test_coin("CAKE")).unwrap().max_notional, None, "ядру предел не отдаётся");
    for (ask, sent) in [("499000", "499000"), ("600000", "400000")] {
        let p = bitget::market_sell::ready(&c, &s, &req("bitget", "CAKE", Side::Sell, ask, "2"), top("2", "2.5")).unwrap();
        assert_eq!((p.qty, p.body["size"].as_str()), (d(sent), Some(sent)));
    }
}
