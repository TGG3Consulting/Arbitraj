//! Файл: tests/band_book_688.rs
//! Что проверяет: решение 688 на настоящих адаптерах (их mod.rs trade), два запасных пути цены:
//! - числа и предела нет — цена по свежему стакану в памяти: Phemex и XT, кадр стакана CAKE — ЗАПИСЬ 24.12.2026;
//! - в отказе числа нет — официальный предел запросом: OKX 51006 (ответ price-limit SOL-USDT — ЗАПИСЬ, instType MARGIN), HTX
//!   (последняя сделка CAKE — ЗАПИСЬ), Bybit 170371 (ответ составлен по документации).
//! Сами отказы — проверка механизма, составлено по документации.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common,cex_public_common}, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;

use arb::core::types::Side;
use arb::gateway::errors::ErrorCode;
use band_688_common::feed::with_book;
use band_688_common::*;
use serde_json::{Value, json};

/// Стакан записи: 1000 монет — третий уровень, 500 — второй, 250 — первый. Каждый отказ поднимает цену, количество прежнее; третий
/// новый ордер — последний (stuck.unsent_retries_max = 3), ядро получает первый отказ.
#[tokio::test]
async fn the_book_names_the_price_on_the_real_adapters() {
    for (v, code, want) in [
        ("phemex", ErrorCode::OrderRejected, ["priceEp=148100000", "priceEp=148200000", "priceEp=148300000"]),
        ("xt", ErrorCode::PriceOutOfRange, ["\"price\":1.483", "\"price\":1.484", "\"price\":1.485"]),
    ] {
        let e = env("book", v, None, Some(3)).await;
        let x = with_book(&e, v).await;
        e.srv.on(case(v).place, Some(refusal(v)));
        let mut r = ask(v, Side::Sell);
        r.qty = d("2000");
        let err = x.trade(r).await.unwrap_err();
        let all = orders(&e, v);
        assert_eq!(all.len(), 4, "{v}: {} {all:#?}", err.message);
        for (o, price) in all[1..].iter().zip(want) {
            assert!(o.contains(price), "{v}: {price} {all:#?}");
        }
        let qty = if v == "phemex" { "baseQtyEv=200000000000" } else { "\"quantity\":2000" };
        assert!(all.iter().all(|o| o.contains(qty)), "{v}: количество прежнее {all:#?}");
        assert_eq!((err.code, err.raw.is_some()), (code, true), "{v}: {}", err.message);
        assert!(err.message.starts_with("пробовали и по 1.48"), "{v}: {}", err.message);
        assert_eq!(e.srv.hits("GET /v4/public/ticker"), 0, "{v}");
    }
}

/// Числа в отказе нет — предел читается один раз официальным запросом, новый ордер — по нему.
#[tokio::test]
async fn a_refusal_without_a_number_asks_for_the_limit() {
    let bybit = json!({"retCode": 170371, "retMsg": "The order price exceeds the price limitation.", "result": {}, "time": 1});
    let okx = json!({"code": "1", "msg": "", "data": [{"ordId": "", "clOrdId": "x", "sCode": "51006",
                     "sMsg": "Order price is not within the price limit"}]});
    let htx = json!({"status": "error", "err-code": "order-limitorder-price-min-error",
                     "err-msg": "Sell price cannot be lower than specific price", "data": null});
    let limit = json!({"retCode": 0, "retMsg": "OK", "time": 1,
                       "result": {"symbol": "CAKEUSDT", "buyLmt": "2.2", "sellLmt": "1.8", "ts": "1"}});
    // HTX: 1,4789 × slmgt 0,9 = 1,33101 — вверх до шага 0,0001.
    let cases: [(&str, Value, &str, Value, &str); 3] = [
        ("bybit", bybit, "GET /v5/market/price-limit?", limit, "1.8"),
        ("okx", okx, "GET /api/v5/public/price-limit?", recorded("okx_price_limit_SOL.json"), "60.15"),
        ("htx", htx, "GET /market/trade?", recorded("htx_trade_cakeusdt.json"), "1.3311"),
    ];
    for (v, refused, path, reply, price) in cases {
        let v = ALL.into_iter().find(|x| *x == v).unwrap();
        let e = env("ask", v, None, Some(3)).await;
        e.srv.on(path, Some((200, reply)));
        e.srv.on(case(v).place, Some((200, refused)));
        let x = venue(&e, v).trade(ask(v, Side::Sell)).await.unwrap_err();
        let all = orders(&e, v);
        assert_eq!(all.len(), 2, "{v}: {} {all:#?}", x.message);
        assert!(has(&all[1], price) && has(&all[1], "100"), "{v}: {all:#?}");
        assert_eq!((e.srv.hits(path), x.code), (1, ErrorCode::PriceOutOfRange), "{v}: {}", x.message);
    }
}
