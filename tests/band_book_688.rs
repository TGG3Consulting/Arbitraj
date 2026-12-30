//! Файл: tests/band_book_688.rs
//! Что проверяет: решение 688 на настоящих адаптерах (их mod.rs trade), два запасных пути цены:
//! - числа и предела нет — цена по свежему стакану в памяти: Phemex, XT, Bitget и KuCoin, кадры стакана CAKE — ЗАПИСЬ;
//! - в отказе числа нет — официальный предел запросом: OKX 51006 (ответ price-limit SOL-USDT — ЗАПИСЬ, instType MARGIN), HTX
//!   (последняя сделка CAKE — ЗАПИСЬ), Bybit 170371 и Bitget 43008 без числа (ответы составлены по документации;
//!   текст Bybit — дословно из таблицы Error Codes, с незаполненным «{}»).
//!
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

/// Официального предела здесь нет (запрос последней сделки отвечает 404). Стакан записи: 1000 монет — третий уровень, 500 —
/// второй, 250 — первый. Каждый отказ поднимает цену, количество прежнее; третий новый ордер — последний (stuck.unsent_retries_max = 3), ядро получает первый отказ.
#[tokio::test]
async fn the_book_names_the_price_on_the_real_adapters() {
    for (v, code, want) in [
        ("phemex", ErrorCode::OrderRejected, ["priceEp=148100000", "priceEp=148200000", "priceEp=148300000"]),
        ("xt", ErrorCode::PriceOutOfRange, ["\"price\":1.483", "\"price\":1.484", "\"price\":1.485"]),
    ] {
        let e = env("book", v, None, Some(3)).await;
        e.srv.on(case(v).asks.unwrap(), Some((404, json!({}))));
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
    let bybit = json!({"retCode": 170371, "retMsg": "Order price cannot be lower than {}, the price limitation", "result": {}, "time": 1});
    let okx = json!({"code": "1", "msg": "", "data": [{"ordId": "", "clOrdId": "x", "sCode": "51006",
                     "sMsg": "Order price is not within the price limit"}]});
    let htx = json!({"status": "error", "err-code": "order-limitorder-price-min-error",
                     "err-msg": "Sell price cannot be lower than specific price", "data": null});
    let limit = json!({"retCode": 0, "retMsg": "OK", "time": 1,
                       "result": {"symbol": "CAKEUSDT", "buyLmt": "2.2", "sellLmt": "1.8", "ts": "1"}});
    let bitget = json!({"code": "43008", "msg": "The current order price cannot be less than", "data": null});
    // 2 × (1 − sellLimitPriceRatio 0,02) = 1,96.
    let tick = json!({"code": "00000", "msg": "success", "data": [{"symbol": "CAKEUSDT", "lastPr": "2"}]});
    let cases: [(&str, Value, &str, Value, &str); 4] = [
        ("bitget", bitget, "GET /api/v2/spot/market/tickers?", tick, "1.96"),
        ("bybit", bybit, "GET /v5/market/price-limit?", limit, "1.8"),
        ("okx", okx, "GET /api/v5/public/price-limit?", recorded("okx_price_limit_SOL.json"), "60.15"),
        // 1,4789 × slmgt 0,9 = 1,33101 — вверх до шага 0,0001.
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

/// KuCoin: первый ордер уже поднят до порога защиты (662: 1,894 × 0,95 = 1,7993 → 1,8); отказ 102429 — порог тот же, поэтому цена
/// дальше идёт по стакану и строго выше ОТПРАВЛЕННОЙ 1,8, а не худшей цены ядра 1,5. Код для ядра прежний — OrderRejected.
#[tokio::test]
async fn kucoin_goes_above_the_price_it_really_sent() {
    let v = "kucoin";
    let e = env("book", v, None, Some(3)).await;
    let x = with_book(&e, v).await;
    e.srv.on(case(v).place, Some(refusal(v)));
    let mut r = ask(v, Side::Sell);
    (r.qty, r.worst_price) = (d("1000"), arb::core::types::OwnPx::for_test(d("1.5")));
    let err = x.trade(r).await.unwrap_err();
    let all = orders(&e, v);
    assert_eq!(all.len(), 4, "{} {all:#?}", err.message);
    for (o, price) in all.iter().zip(["1.8", "1.892", "1.893", "1.894"]) {
        assert!(has(o, price) && has(o, "1000"), "{price} {all:#?}");
    }
    assert_eq!((err.code, err.raw.is_some()), (ErrorCode::OrderRejected, true), "{}", err.message);
    let log = e.journal.list(100, None).await.unwrap();
    assert_eq!(log.iter().filter(|r| r.message.contains("поднята до порога защиты KuCoin")).count(), 1, "решение 662 — как раньше");
}

/// Bitget: числа в отказе нет, запрос последней цены не удался — цена по стакану: 1000 монет — второй уровень, 500 — первый; выше
/// лучшего покупателя ордера нет.
#[tokio::test]
async fn bitget_falls_back_to_the_book() {
    let v = "bitget";
    let e = env("book", v, None, Some(3)).await;
    let x = with_book(&e, v).await;
    let tickers = "GET /api/v2/spot/market/tickers?";
    e.srv.on(tickers, Some((500, json!({"code": "50000", "msg": "x"}))));
    let none = json!({"code": "43008", "msg": "The current order price cannot be less than", "data": null});
    e.srv.on(case(v).place, Some((400, none)));
    let mut r = ask(v, Side::Sell);
    r.qty = d("2000");
    let err = x.trade(r).await.unwrap_err();
    let all = orders(&e, v);
    assert_eq!(all.len(), 3, "{} {all:#?}", err.message);
    for (o, price) in all.iter().zip(["1", "1.485", "1.486"]) {
        assert!(has(o, price) && has(o, "2000"), "{price} {all:#?}");
    }
    assert_eq!((err.code, e.srv.hits(tickers)), (ErrorCode::PriceOutOfRange, 1), "{}", err.message);
}
