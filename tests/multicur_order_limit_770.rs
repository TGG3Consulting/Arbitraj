//! Файл: tests/multicur_order_limit_770.rs
//! Что проверяет: решение 770, П6.2 — лимит и запрет биржи на ордер обмена: ответ 401, 403, 429 — отказ биржи без метки «не отправлялся», а своя пауза после него —
//! уже с меткой: запрос не ушёл. OKX 50013 и XT GATEWAY_… у ордера обмена — «исход неизвестен». Паузы бирж действуют на весь процесс, поэтому этот тест — отдельная программа, и он в ней один; лимит на вопрос об ордере —
//! tests/multicur_order_ask_limit_770.rs. Ответы составлены по документации.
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
use serde_json::json;

#[tokio::test]
async fn limit_on_the_order() {
    let mut paused = vec![];
    for v in MULTI {
        let s = shop("limit", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&pair(coin(v), BASE), Side::Sell)).await.unwrap();
        let usual = TradeRequest { client_id: None, ..req.clone() };
        // Код лимита, о котором документы не говорят, принят ли ордер: у ордера обмена исход неизвестен, у обычного — прежний лимит.
        let murky = match v {
            "okx" => Some(json!({"code": "50013", "msg": "Systems are busy", "data": []})),
            "xt" => Some(json!({"rc": 1, "mc": "GATEWAY_0001", "ma": [], "result": null})),
            _ => None,
        };
        s.set("venue.rate_limit_pause_ms", json!(1)).await;
        if let Some(body) = murky {
            for (ask, code) in [(&req, ErrorCode::OutcomeUnknown), (&usual, ErrorCode::RateLimited)] {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                s.e.srv.on(bench::case(v).place, Some((200, body.clone())));
                let n = s.orders().len();
                let e = s.x.trade(ask.clone()).await.unwrap_err();
                assert_eq!((e.code, e.unsent, s.orders().len()), (code, false, n + 1), "{v}: {e:?}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        s.set("venue.rate_limit_pause_ms", json!(600_000)).await;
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
                // 403 без кода биржи — не ключ (WAF): у ордера обмена это лимит, проходит сам.
                assert!(status != 403 || e.code != ErrorCode::InsufficientPermissions, "{v}: {e:?}");
            }
        }
    }
    paused.dedup();
    assert!(paused.len() >= 6, "паузы сработали не у всех: {paused:?}");
}
