//! Файл: tests/limits_entry_live_662.rs
//! Что проверяет: решение 662 — Venue::price_band настоящего адаптера Binance берёт лучшего покупателя из стакана в памяти:
//! свежий стакан — нижняя граница продажи от покупателя; устаревший — границы PRICE_RANGE у продажи нет; запросы те же.
//! Локальные REST и WebSocket; ВСЕ ответы и кадр стакана СОСТАВЛЕНЫ ПО ФОРМАТУ документации (rest-api.md,
//! web-socket-streams.md «Partial Book Depth Streams»): живых записей нет.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/limits_662_common, tests/common/lost_reply_619.rs, arb::venues::binance.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod limits_662_common;

use std::sync::Arc;
use std::time::Duration;

use arb::core::types::Side;
use arb::gateway::contract::Venue;
use arb::settings::value::Scope;
use arb::venues::binance::Binance;
use futures_util::{SinkExt, StreamExt};
use limits_662_common::*;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// WebSocket Binance: ответ на SUBSCRIBE и один кадр стакана (покупатель 0,85); дальше — тишина. Возвращает адрес.
async fn ws() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else { return };
                while let Some(Ok(Message::Text(m))) = ws.next().await {
                    let v: Value = serde_json::from_str(&m).unwrap();
                    let ack = json!({"result": null, "id": v["id"]});
                    let book = json!({"stream": "farusdt@depth20@100ms", "data": {"lastUpdateId": 7,
                        "bids": [["0.85", "1500"]], "asks": [["0.86", "900"]]}});
                    for x in [ack, book] {
                        let _ = ws.send(Message::Text(x.to_string().into())).await;
                    }
                }
            });
        }
    });
    url
}

#[tokio::test]
async fn price_band_takes_the_best_buyer_from_the_book_in_memory() {
    let mut set = binance_settings();
    set.push(("venue.ws_url", json!(ws().await)));
    set.push(("venue.symbols_stale_s", json!(3600)));
    let keys = [("binance.api_key", "k"), ("binance.api_secret", "s")];
    let e = lost::env("entry-live", "binance", &keys, &set).await;
    // Фильтр — от 0,2 до 5 референсной цены; правило исполнения — от 0,9 до 1,1.
    let filter = json!({"filterType": "PERCENT_PRICE_BY_SIDE", "bidMultiplierUp": "5", "bidMultiplierDown": "0.2",
                        "askMultiplierUp": "5", "askMultiplierDown": "0.2", "avgPriceMins": 5});
    binance_routes(&e, far_info(vec![filter]), "0");
    let rules = json!({"symbolRules": [{"symbol": FAR, "rules": [{"ruleType": "PRICE_RANGE", "bidLimitMultUp": "1.1",
        "bidLimitMultDown": "0.9", "askLimitMultUp": "1.1", "askLimitMultDown": "0.9"}]}]});
    e.srv.on("GET /api/v3/executionRules", Some((200, rules)));
    e.srv.on("GET /api/v3/referencePrice?", Some((200, json!({"symbol": FAR, "referencePrice": "1", "timestamp": 1}))));
    e.srv.on("GET /api/v3/avgPrice?", Some((200, json!({"mins": 5, "price": "1", "closeTime": 1}))));
    let v: Arc<dyn Venue> = Arc::new(Binance::new(crate::ctx_619!(binance, e, taps)));
    with_fees(&v, "FAR").await;
    let far = coin("FAR");
    let read = async || v.price_band(&arb::core::types::Pair::for_test(&far, arb::core::types::Cash::Base)).await.unwrap().unwrap();
    // Стакан и правила приходят фоном.
    let mut ready = false;
    for _ in 0..500 {
        ready = v.quote_snapshot(&arb::core::types::Pair::for_test(&far, arb::core::types::Cash::Base), Side::Sell).await.is_ok() && read().await.note.contains("PRICE_RANGE");
        if ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(ready, "стакан или правила исполнения не получены");
    let paths = ["referencePrice?", "avgPrice?", "ticker/price", "depth?", "executionRules", "exchangeInfo"];
    let hits = || paths.map(|p| e.srv.hits(&format!("GET /api/v3/{p}")));
    let spent = |a: [usize; 6]| {
        let b = hits();
        std::array::from_fn::<usize, 6, _>(|i| b[i] - a[i])
    };
    // Референсная 1, покупатель 0,85: нижняя граница 0,85 × 0,9, верхняя — фильтра; покупка — от референсной.
    let before = hits();
    let b = read().await;
    assert_eq!((b.sell_min, b.sell_max), (Some(d("0.765")), Some(d("5"))), "{}", b.note);
    assert_eq!((b.buy_min, b.buy_max), (Some(d("0.9")), Some(d("1.1"))));
    assert_eq!(spent(before), [1, 1, 0, 0, 0, 0], "те же два запроса, что без правила");
    // Стакан устарел: у продажи остаётся граница фильтра, запросов столько же.
    let at = Scope::Venue("binance".into());
    e.settings.set("venue.book_stale_ms", at, Some(json!(1)), "тест").await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let before = hits();
    let b = read().await;
    assert_eq!((b.sell_min, b.sell_max), (Some(d("0.2")), Some(d("5"))), "{}", b.note);
    assert!(b.note.contains("нет свежего стакана"), "{}", b.note);
    assert_eq!(spent(before), [1, 1, 0, 0, 0, 0]);
}
