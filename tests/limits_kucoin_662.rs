//! Файл: tests/limits_kucoin_662.rs
//! Что проверяет: решение 662, KuCoin — лимитная продажа не глубже порога защиты priceLimitRate:
//! - формула на записанной паре CAKE (cex_public_2026-12-24, порог 0,05);
//! - Venue::trade настоящего адаптера: локальные REST и WebSocket отдают ЗАПИСАННЫЕ 04.11.2026 справочник пар и кадр стакана
//!   (tests/data/cex_samples_2026_11_04); ставка комиссии и отказ на ордер составлены по формату документации. Свежий стакан —
//!   цена в теле ордера поднята; внутри порога, у покупки и при устаревшем стакане — прежняя.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{limits_662_common,cex_public_common}, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod cex_public_common;
mod limits_662_common;

use std::sync::Arc;
use std::time::Duration;

use arb::core::types::Side;
use arb::gateway::contract::Venue;
use arb::settings::value::Scope;
use arb::venues::kucoin::{self, order_rules::protect};
use futures_util::{SinkExt, StreamExt};
use limits_662_common::*;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const PLACE: &str = "POST /api/v1/hf/orders/sync";
const DIR: &str = "tests/data/cex_samples_2026_11_04";

#[test]
fn sale_price_is_not_below_the_threshold() {
    let data: Value = serde_json::from_str(&cex_public_common::read("kucoin_symbols.json").unwrap()).unwrap();
    let (map, _) = kucoin::symbols_parse::parse_list(&data["data"], "USDT").unwrap();
    let rate = map["CAKE"].price_limit_rate;
    assert_eq!(rate, Some(d("0.05")));
    // Лучший покупатель 1 — составлен.
    let best = Some(Decimal::ONE);
    assert_eq!(protect(rate, best, d("0.94")), d("0.95"), "глубже порога — порог");
    for same in ["0.95", "0.96", "1"] {
        assert_eq!(protect(rate, best, d(same)), d(same), "внутри порога — та же");
    }
    // Проверка механизма: нет порога, нет покупателя, порог не больше нуля — цена прежняя.
    for (r, b) in [(None, best), (rate, None), (Some(Decimal::ONE), best)] {
        assert_eq!(protect(r, b, d("0.94")), d("0.94"));
    }
}

/// Записанный кадр стакана CAKE (тема level2Depth50).
fn frame() -> String {
    let text = std::fs::read_to_string(format!("{DIR}/kucoin_ws.jsonl")).unwrap();
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).unwrap()["msg"].as_str().map(str::to_string))
        .find(|m| m.contains("\"topic\":\"/spotMarket/level2Depth50:CAKE-USDT\""))
        .unwrap()
}

/// WebSocket KuCoin: welcome, ack на подписку, один записанный кадр стакана; дальше — тишина. Возвращает адрес.
async fn ws() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else { return };
                let _ = ws.send(Message::Text(json!({"id": "w", "type": "welcome"}).to_string().into())).await;
                while let Some(Ok(Message::Text(m))) = ws.next().await {
                    let v: Value = serde_json::from_str(&m).unwrap();
                    if v["type"] == "subscribe" {
                        let _ = ws.send(Message::Text(json!({"id": v["id"], "type": "ack"}).to_string().into())).await;
                        let _ = ws.send(Message::Text(frame().into())).await;
                    }
                }
            });
        }
    });
    url
}

#[tokio::test]
async fn trade_raises_only_a_sale_deeper_than_the_threshold_on_a_fresh_book() {
    let keys = [("kucoin.api_key", "k"), ("kucoin.api_secret", "s"), ("kucoin.api_passphrase", "p")];
    let set = [
        ("venue.api_key_version", json!("3")),
        ("venue.order_time_in_force", json!("IOC")),
        ("venue.fee_cache_s", json!(3600)),
        ("venue.fee_requests_per_sec", json!(10)),
        ("feed.stale_after_ms", json!(60000)),
        ("venue.book_stale_ms", json!(60000)),
        ("venue.depth_levels", json!(50)),
        ("venue.ws_subs_per_sec", json!(10)),
        ("venue.ws_symbols_per_conn", json!(100)),
        ("venue.ws_reconnect_pause_ms", json!(60000)),
    ];
    let e = lost::env("protect", "kucoin", &keys, &set).await;
    let read = |f: &str| serde_json::from_str::<Value>(&std::fs::read_to_string(format!("{DIR}/{f}")).unwrap()).unwrap();
    let mut bullet = read("kucoin_bullet_public.json");
    bullet["data"]["instanceServers"][0]["endpoint"] = json!(ws().await);
    e.srv.on("GET /api/v2/symbols", Some((200, read("kucoin_symbols_v2.json"))));
    e.srv.on("POST /api/v1/bullet-public", Some((200, bullet)));
    let fee = json!([{"symbol": "CAKE-USDT", "takerFeeRate": "0.001", "makerFeeRate": "0.001"}]);
    e.srv.on("GET /api/v1/trade-fees", Some((200, json!({"code": "200000", "data": fee}))));
    e.srv.on(PLACE, Some((200, json!({"code": "400100", "msg": "order rejected"}))));
    let v: Arc<dyn Venue> = Arc::new(kucoin::Kucoin::new(crate::ctx_619!(kucoin, e, taps)));
    with_fees(&v, "CAKE").await;
    let cake = coin("CAKE");
    for _ in 0..500 {
        if v.quote_snapshot(&arb::core::types::Pair::for_test(&cake, arb::core::types::Cash::Base), Side::Sell).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let best = v.quote_snapshot(&arb::core::types::Pair::for_test(&cake, arb::core::types::Cash::Base), Side::Sell).await.unwrap().book().unwrap().bids[0].price;
    let sent = async |side, worst: &str| {
        let before = e.srv.hits(PLACE);
        v.trade(req("kucoin", "CAKE", side, "10", worst)).await.unwrap_err();
        assert_eq!(e.srv.hits(PLACE), before + 1, "ровно один ордер");
        let last = e.srv.last(PLACE);
        let body: Value = serde_json::from_str(&last[last.find('{').unwrap()..]).unwrap();
        assert_eq!(body["size"], "10");
        d(body["price"].as_str().unwrap())
    };
    // Лучший покупатель записи 1,894; порог 1,7993 → вверх до шага 0,001.
    assert_eq!((best, sent(Side::Sell, "1.5").await), (d("1.894"), d("1.8")));
    assert_eq!(sent(Side::Sell, "1.85").await, d("1.85"), "внутри порога — прежняя");
    assert_eq!(sent(Side::Buy, "1.5").await, d("1.5"), "покупка — прежняя");
    // Стакан устарел — цена прежняя.
    let at = Scope::Venue("kucoin".into());
    e.settings.set("venue.book_stale_ms", at, Some(json!(1)), "тест").await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(sent(Side::Sell, "1.5").await, d("1.5"));
}
