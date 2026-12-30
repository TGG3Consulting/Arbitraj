//! Файл: tests/multicur_order_limit_770.rs
//! Что проверяет: решение 770, П6.2 — лимит и запрет биржи на вопрос об ордере и на сам ордер обмена: HTTP 429 с телом «ордера нет» — «не прочитали»; ответ 401, 403, 429
//! на ордер — отказ биржи без метки «не отправлялся», а своя пауза после него — уже с меткой: запрос не ушёл. Паузы бирж действуют на весь процесс,
//! поэтому этот тест — отдельная программа, и он в ней один. Ответы составлены по документации.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::core::types::{Side, TradeRequest};
use arb::gateway::errors::ErrorCode;
use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, coin, pair, shop};
use serde_json::{Value, json};

/// Запрос ордера по своему ID и тело «ордера нет» — у бирж, где этот ответ назван.
fn absent(v: &str) -> Option<(&'static str, Value)> {
    Some(match v {
        "binance" => ("GET /api/v3/order?", json!({"code": -2013, "msg": "Order does not exist."})),
        "bybit" => ("GET /v5/order/realtime?", json!({"retCode": 0, "retMsg": "OK", "result": {"list": []}, "time": 1})),
        "htx" => ("GET /v1/order/orders/getClientOrder?", json!({"status": "error", "err-code": "base-record-invalid", "err-msg": "record invalid", "data": null})),
        "okx" => ("GET /api/v5/trade/order?", json!({"code": "51603", "msg": "Order does not exist", "data": []})),
        "bitget" => ("GET /api/v2/spot/trade/orderInfo?", json!({"code": "43001", "msg": "The order does not exist", "data": null})),
        "poloniex" => ("GET /orders/cid:", json!({"code": 21301, "message": "Order not found"})),
        _ => return None,
    })
}

#[tokio::test]
async fn limit_is_not_an_answer() {
    let mut paused = vec![];
    for v in MULTI {
        let s = shop("limit", v).await;
        s.set("venue.rate_limit_pause_ms", json!(600_000)).await;
        let (req, saved) = s.x.prepare_order(s.ask(&pair(coin(v), BASE), Side::Sell)).await.unwrap();
        let usual = TradeRequest { client_id: None, ..req.clone() };
        for status in [401, 429, 403] {
            s.e.srv.on(bench::case(v).place, Some((status, json!({}))));
            let n = s.orders().len();
            let e = s.x.trade(req.clone()).await.unwrap_err();
            if s.orders().len() == n {
                // Пауза от прежнего ответа: запрос не ушёл.
                assert_eq!((e.code, e.unsent), (ErrorCode::RateLimited, true), "{v} {status}: {e:?}");
                let e = s.x.trade(usual.clone()).await.unwrap_err();
                assert_eq!((e.code, e.unsent, s.orders().len()), (ErrorCode::RateLimited, false, n), "{v} {status}: {e:?}");
                paused.push(v);
            } else {
                assert!(!e.unsent, "{v} {status}: {e:?}");
            }
        }
        // Вопрос об ордере — у другого адаптера с тем же процессом: пауза или сам ответ 429 — всё равно не «нет».
        if let Some((path, body)) = absent(v) {
            s.e.srv.on(path, Some((429, body)));
            let got = s.x.find_order(&saved, chrono::Utc::now()).await;
            assert!(got.is_err(), "{v}: {got:?}");
        }
    }
    paused.dedup();
    assert!(paused.len() >= 6, "паузы сработали не у всех: {paused:?}");
}
