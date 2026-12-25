//! Файл: tests/limits_rules_662.rs
//! Что проверяет: решение 662 — отказы по цене узнаются:
//! - Poloniex, записанный справочник 24.12.2026 (cex_public_2026-12-24): за границами lowestAsk / highestBid — PriceOutOfRange, меньше
//!   минимума — OrderRejected, рыночную продажу граница не останавливает;
//! - Bybit, записанный справочник 04.11.2026; ответ price-limit составлен по формату документации: продажа ниже sellLmt —
//!   PriceOutOfRange, покупка выше buyLmt — OrderRejected, как раньше;
//! - коды «размер» дают понятную причину через настоящий вид ошибки адаптера (сообщения бирж составлены по таблицам ошибок).
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{limits_662_common,cex_public_common}, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod cex_public_common;
mod limits_662_common;

use arb::core::types::Side;
use arb::gateway::errors::ErrorCode;
use arb::notify::reason::human;
use arb::venues::{bybit, okx, phemex, poloniex};
use chrono::Utc;
use limits_662_common::*;
use serde_json::{Value, json};

fn read(path: &str) -> Value {
    serde_json::from_str(&cex_public_common::read(path).unwrap()).unwrap()
}

/// PAXG: lowestAsk 6; GUA: highestBid 1.
#[tokio::test]
async fn poloniex_price_bounds_are_a_price_refusal() {
    let e = lost::env("rules", "poloniex", &[], &[("venue.order_time_in_force", json!("IOC"))]).await;
    let c = crate::ctx_619!(poloniex, e);
    let (map, _) = poloniex::symbols_parse::parse_list(&read("poloniex_markets.json"), "USDT").unwrap();
    let s = poloniex::symbols::Symbols::default();
    s.load(map, Utc::now());
    let code = async |ticker: &str, side, qty: &str, worst: &str| {
        let r = req("poloniex", ticker, side, qty, worst);
        poloniex::order_rules::ready(&c, &s, &r).await.map(|p| p.price).map_err(|e| e.code)
    };
    assert_eq!(code("PAXG", Side::Sell, "1", "5").await, Err(ErrorCode::PriceOutOfRange));
    assert_eq!(code("GUA", Side::Buy, "10", "1.5").await, Err(ErrorCode::PriceOutOfRange));
    assert_eq!(code("PAXG", Side::Sell, "0.1", "5").await, Err(ErrorCode::OrderRejected), "сумма меньше минимума — не цена");
    assert_eq!(code("PAXG", Side::Sell, "1", "7").await, Ok(d("7")), "внутри границы — как раньше");
    let p = poloniex::market_sell::ready(&c, &s, &req("poloniex", "PAXG", Side::Sell, "1", "5")).unwrap();
    assert_eq!((p.qty, p.body["type"].as_str()), (d("1"), Some("MARKET")));
}

#[tokio::test]
async fn bybit_sale_below_sell_limit_is_a_price_refusal() {
    let set = [
        ("venue.order_time_in_force", json!("IOC")),
        ("venue.my_trades_limit", json!(100)),
        ("venue.price_limit_check", json!(true)),
    ];
    let e = lost::env("rules", "bybit", &[], &set).await;
    let c = bybit::ctx::Ctx::new(e.settings.clone(), e.vault.clone(), reqwest::Client::new(), e.journal.clone(), e.raw.clone());
    let data = read("tests/data/cex_samples_2026_11_04/bybit_instruments_spot.json");
    let s = bybit::symbols::Symbols::default();
    s.load(bybit::symbols::parse_list(&data["result"], "USDT").unwrap(), Utc::now());
    let limit = json!({"retCode": 0, "retMsg": "OK", "result": {"symbol": "CAKEUSDT", "buyLmt": "2", "sellLmt": "1.8", "ts": "1"}});
    e.srv.on("GET /v5/market/price-limit?", Some((200, limit)));
    let ready = async |side, worst: &str| {
        let r = req("bybit", "CAKE", side, "10", worst);
        bybit::order_rules::ready(&c, &s, &r).await.map(|p| p.price).map_err(|e| e.code)
    };
    assert_eq!(ready(Side::Sell, "1.7").await, Err(ErrorCode::PriceOutOfRange));
    assert_eq!(ready(Side::Sell, "1.8").await, Ok(d("1.8")));
    assert_eq!(ready(Side::Buy, "2.1").await, Err(ErrorCode::OrderRejected), "покупка — как раньше");
}

#[test]
fn size_refusals_have_a_plain_reason() {
    let e = okx::errors::from_code("51202", "Market order amount exceeds the maximum amount", okx::errors::Op::Trade, "{}");
    assert_eq!(human(&e.message).text, "OKX: рыночный ордер больше предела биржи");
    let e = phemex::errors::from_code(200, "11114", "TE_ORDER_VALUE_TOO_LARGE", phemex::errors::Op::Trade, "{}");
    assert_eq!(human(&e.message).text, "Phemex: количество или сумма ордера больше предела биржи");
    assert_eq!(e.code, ErrorCode::OrderRejected, "код шлюза прежний");
    let e = poloniex::errors::from_code(400, "21356", "x", poloniex::errors::Op::Trade, "{}");
    let r = human(&e.message);
    assert_eq!((r.text.as_str(), r.answer), ("Poloniex: ордер слишком сильно сдвинул бы цену — нужен меньший объём", None));
    // Кода в словаре нет — его текст виден как есть.
    let e = phemex::errors::from_code(200, "39999", "SOMETHING", phemex::errors::Op::Trade, "{}");
    assert_eq!(human(&e.message).answer.as_deref(), Some("Phemex 39999: SOMETHING"));
}
