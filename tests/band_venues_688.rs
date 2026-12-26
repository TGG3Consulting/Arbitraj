//! Файл: tests/band_venues_688.rs
//! Что проверяет: решение 688 на настоящих адаптерах 12 бирж (стенд tests/band_688_common): отказ по нижнему пределу цены — второй
//! ордер на то же количество по цене внутри предела; покупка, рыночная продажа, FOK, незаданный предел попыток — ровно один прежний
//! ордер; без числа и свежего стакана — исходный отказ; до первого ордера — ни одного нового запроса.
//! Тексты HTX, BingX, MEXC — по записям, остальное — проверка механизма, составлено по документации.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common,cex_public_common}, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;

use arb::core::types::Side;
use arb::gateway::errors::ErrorCode;
use band_688_common::*;
use serde_json::json;

/// Код отказа, который видит ядро: у Phemex — прежний OrderRejected (рыночного после него нет).
fn code(v: &str) -> ErrorCode {
    if v == "phemex" { ErrorCode::OrderRejected } else { ErrorCode::PriceOutOfRange }
}

/// Отказ с числом или с официальным пределом: второй ордер — то же количество, цена — предел; он тоже отклонён — исходный отказ с
/// пояснением, третьего ордера без свежего стакана нет. Предел запрашивается один раз и только после отказа.
#[tokio::test]
async fn the_second_order_is_at_the_limit() {
    for v in ALL {
        let (c, e) = (case(v), env("second", v, None, Some(3)).await);
        e.srv.on(c.place, Some(refusal(v)));
        let x = venue(&e, v).trade(ask(v, Side::Sell)).await.unwrap_err();
        let all = orders(&e, v);
        assert_eq!((x.code, x.raw.is_some()), (code(v), true), "{v}: {} {all:#?}", x.message);
        assert!(has(&all[0], c.worst) || v == "phemex", "{v}: {all:#?}");
        match c.next {
            Some(price) => {
                assert_eq!(all.len(), 2, "{v}: {} {all:#?}", x.message);
                assert!(has(&all[1], price) && has(&all[1], c.qty) && !has(&all[1], c.worst), "{v}: {all:#?}");
                assert!(x.message.starts_with(&format!("пробовали и по {price} — не продано: ")), "{v}: {}", x.message);
            }
            None => {
                assert_eq!(all.len(), 1, "{v}: {} {all:#?}", x.message);
                assert!(!x.message.contains("пробовали"), "{v}: {}", x.message);
            }
        }
        let asked = c.asks.map_or(0, |p| e.srv.hits(p));
        assert_eq!(asked, usize::from(c.asks.is_some()), "{v}: {:#?}", e.srv.all("GET "));
        let n = notes(&e).await;
        assert_eq!(n.len(), 1, "{v}: {n:#?}");
    }
}

/// Предел попыток 0 или не задан — один ордер, ошибка без пояснений, предел у биржи не спрашивается.
#[tokio::test]
async fn no_limit_means_no_second_order() {
    for v in ALL {
        for (name, max) in [("zero", Some(0)), ("unset", None)] {
            let (c, e) = (case(v), env(name, v, None, max).await);
            e.srv.on(c.place, Some(refusal(v)));
            let x = venue(&e, v).trade(ask(v, Side::Sell)).await.unwrap_err();
            assert_eq!((orders(&e, v).len(), x.code), (1, code(v)), "{v} {name}: {}", x.message);
            assert!(!x.message.contains("пробовали") && notes(&e).await.is_empty(), "{v} {name}: {}", x.message);
            assert_eq!(c.asks.map_or(0, |p| e.srv.hits(p)), 0, "{v} {name}");
        }
    }
}

/// FOK — ровно один ордер и исходный отказ.
#[tokio::test]
async fn fok_is_left_alone() {
    for v in ALL.into_iter().filter(|v| *v != "xt") {
        let fok = match v {
            "mexc" => "FILL_OR_KILL",
            "phemex" => "FillOrKill",
            "binance" | "bingx" | "bybit" | "poloniex" => "FOK",
            _ => "fok",
        };
        let e = env("fok", v, Some(fok), Some(3)).await;
        e.srv.on(case(v).place, Some(refusal(v)));
        let x = venue(&e, v).trade(ask(v, Side::Sell)).await.unwrap_err();
        assert_eq!((orders(&e, v).len(), x.code), (1, code(v)), "{v}: {}", x.message);
        assert!(!x.message.contains("пробовали"), "{v}: {}", x.message);
    }
}

/// Покупка и рыночная продажа с тем же ответом биржи — по одному ордеру.
#[tokio::test]
async fn buy_and_market_sale_are_one_order() {
    for v in ALL {
        let e = env("same", v, None, Some(3)).await;
        e.srv.on(case(v).place, Some(refusal(v)));
        let x = venue(&e, v);
        let _ = x.trade(ask(v, Side::Buy)).await;
        assert_eq!(orders(&e, v).len(), 1, "{v}: покупка {:#?}", orders(&e, v));
        let _ = x.trade_market_sell(ask(v, Side::Sell)).await;
        assert_eq!(orders(&e, v).len(), 2, "{v}: рыночная {:#?}", orders(&e, v));
        assert!(notes(&e).await.is_empty(), "{v}");
        assert_eq!(case(v).asks.map_or(0, |p| e.srv.hits(p)), 0, "{v}");
    }
}

/// До первого ордера и при любом другом отказе — прежние запросы: справочник, счёт (HTX, Gate, MEXC, Binance), ордер.
#[tokio::test]
async fn nothing_new_is_asked_before_the_first_order() {
    for v in ALL {
        let e = env("plain", v, None, Some(3)).await;
        let other = match v {
            "binance" => (400, json!({"code": -1121, "msg": "Invalid symbol."})),
            "bingx" => (200, json!({"code": 100400, "msg": "x"})),
            "bitget" => (400, json!({"code": "40034", "msg": "x"})),
            "bybit" => (200, json!({"retCode": 170121, "retMsg": "Invalid symbol."})),
            "coinex" => (200, json!({"code": 3613, "data": {}, "message": "x"})),
            "gate" => (400, json!({"label": "INVALID_PARAM_VALUE", "message": "x"})),
            "htx" => (200, json!({"status": "error", "err-code": "order-invalid-price", "err-msg": "x", "data": null})),
            "mexc" => (400, json!({"code": 30014, "msg": "x"})),
            "okx" => (200, json!({"code": "1", "msg": "", "data": [{"ordId": "", "sCode": "51000", "sMsg": "x"}]})),
            "phemex" => (200, json!({"code": 11053, "msg": "TE_PRICE_TOO_LARGE", "data": null})),
            "poloniex" => (400, json!({"code": 21310, "message": "Order price must be less than max price"})),
            _ => (200, json!({"rc": 1, "mc": "ORDER_001", "ma": [], "result": null})),
        };
        e.srv.on(case(v).place, Some(other));
        let x = venue(&e, v).trade(ask(v, Side::Sell)).await.unwrap_err();
        assert_eq!(orders(&e, v).len(), 1, "{v}: {}", x.message);
        assert!(!x.message.contains("пробовали") && notes(&e).await.is_empty(), "{v}: {}", x.message);
        let old = match v {
            "binance" | "bitget" | "gate" | "htx" | "mexc" => 3,
            _ => 2,
        };
        // Правила исполнения Binance читаются фоном (решение 662) — к продаже не относятся.
        let all: Vec<_> = e.srv.all("").into_iter().filter(|l| !l.contains("/executionRules")).collect();
        assert_eq!(all.len(), old, "{v}: {all:#?}");
    }
}

/// XT: опора предела не подтверждена (решение 392) — запроса последней цены в пути продажи нет.
#[tokio::test]
async fn xt_never_reads_the_last_price() {
    let e = env("xt", "xt", None, Some(3)).await;
    e.srv.on(case("xt").place, Some(refusal("xt")));
    venue(&e, "xt").trade(ask("xt", Side::Sell)).await.unwrap_err();
    assert_eq!(e.srv.hits("GET /v4/public/ticker"), 0, "{:#?}", e.srv.all(""));
}

/// Poloniex: местный отказ ниже lowestAsk — ордер сразу по lowestAsk, запроса предела нет.
#[tokio::test]
async fn poloniex_local_refusal_goes_to_the_lowest_ask() {
    let e = env("lowest", "poloniex", None, Some(3)).await;
    let mut r = recorded("poloniex_markets.json").as_array().unwrap().iter().find(|r| r["symbol"] == "CAKE_USDT").unwrap().clone();
    r["symbolTradeLimit"]["lowestAsk"] = json!("1.8");
    e.srv.on("GET /markets ", Some((200, json!([r]))));
    e.srv.on(case("poloniex").place, Some(refusal("poloniex")));
    let x = venue(&e, "poloniex").trade(ask("poloniex", Side::Sell)).await.unwrap_err();
    let all = orders(&e, "poloniex");
    assert_eq!(all.len(), 1, "первый ордер отклонён местным правилом: {all:#?}");
    assert!(has(&all[0], "1.8") && has(&all[0], "100"), "{all:#?}");
    assert_eq!(x.code, ErrorCode::PriceOutOfRange, "{}", x.message);
    assert_eq!(e.srv.hits("GET "), 1, "только справочник: {:#?}", e.srv.all(""));
}

/// Сбой запроса официального предела — исходный отказ, второго ордера без стакана нет (лимит запросов — tests/band_sell_688.rs:
/// пауза биржи общая на процесс и задела бы соседние тесты).
#[tokio::test]
async fn a_failed_limit_request_keeps_the_refusal() {
    for v in ["binance", "gate", "mexc"] {
        let (c, e) = (case(v), env("fail", v, None, Some(3)).await);
        e.srv.on(c.place, Some(refusal(v)));
        e.srv.on(c.asks.unwrap(), Some((500, json!({"code": -1, "msg": "x"}))));
        let x = venue(&e, v).trade(ask(v, Side::Sell)).await.unwrap_err();
        assert_eq!((orders(&e, v).len(), x.code), (1, ErrorCode::PriceOutOfRange), "{v}: {}", x.message);
    }
}

/// Второй ордер ушёл, ответ потерян: ошибка несёт ЕГО свой ID; выяснение по нему находит частичное исполнение — один факт,
/// третьего ордера нет. Poloniex, ответы составлены по документации.
#[tokio::test]
async fn a_lost_second_order_is_found_by_its_own_id() {
    let v = "poloniex";
    let e = env("lost", v, None, Some(3)).await;
    let mut r = recorded("poloniex_markets.json").as_array().unwrap().iter().find(|r| r["symbol"] == "CAKE_USDT").unwrap().clone();
    e.srv.on("GET /markets ", Some((200, json!([r]))));
    let x = venue(&e, v);
    // Первый ордер биржа отклонила; к этому времени в справочнике есть граница — новый ордер идёт по ней, ответа на него нет.
    e.srv.on(case(v).place, Some(refusal(v)));
    x.trade(ask(v, Side::Sell)).await.unwrap_err();
    r["symbolTradeLimit"]["lowestAsk"] = json!("1.8");
    e.srv.on("GET /markets ", Some((200, json!([r]))));
    let x = venue(&e, v);
    e.srv.on(case(v).place, None);
    e.srv.on("GET /orders/cid:", Some((400, json!({"code": 24101, "message": "Order not found"}))));
    let lost = x.trade(ask(v, Side::Sell)).await.unwrap_err();
    assert_eq!(lost.code, ErrorCode::OutcomeUnknown, "{}", lost.message);
    let all = orders(&e, v);
    assert_eq!(all.len(), 2, "после потерянного ответа ордеров нет: {all:#?}");
    let id = |l: &str| serde_json::from_str::<serde_json::Value>(&l[l.find('{').unwrap()..]).unwrap()["clientOrderId"].as_str().unwrap().to_string();
    let p = *lost.pending.unwrap();
    assert_eq!(p.key(), id(&all[1]));
    assert_ne!(id(&all[0]), id(&all[1]), "у каждой постановки свой ID");
    assert!(lost.message.starts_with("после отказа по цене отправлено 100 по 1.8: "), "{}", lost.message);
    let order = json!({"id": "77", "clientOrderId": p.key(), "symbol": "CAKE_USDT", "side": "SELL", "quantity": "100",
                       "filledQuantity": "40", "filledAmount": "72", "state": "PARTIALLY_CANCELED",
                       "createTime": chrono::Utc::now().timestamp_millis()});
    e.srv.on("GET /orders/cid:", Some((200, order.clone())));
    e.srv.on("GET /orders/77/trades", Some((200, json!([{"quantity": "40", "feeAmount": "0.1", "feeCurrency": "USDT"}]))));
    let found = x.resolve_trade(ask(v, Side::Sell), &p).await.unwrap().expect("ордер найден");
    assert_eq!((found.filled_qty, found.request.qty, found.request.worst_price), (d("40"), d("100"), d("1")));
    assert_eq!(orders(&e, v).len(), 2);
}

/// По новой цене сумма больше максимума пары (Gate, запись справочника: max_quote_amount 5 000 000) — ордер останавливает местное
/// правило, на биржу он не уходит, ядро получает первый отказ.
#[tokio::test]
async fn a_sum_above_the_pair_maximum_keeps_the_refusal() {
    let e = env("max", "gate", None, Some(3)).await;
    e.srv.on(case("gate").place, Some(refusal("gate")));
    let mut r = ask("gate", Side::Sell);
    r.qty = d("4000000");
    let x = venue(&e, "gate").trade(r).await.unwrap_err();
    assert_eq!((orders(&e, "gate").len(), x.code), (1, ErrorCode::PriceOutOfRange), "{}", x.message);
    assert!(x.raw.is_some() && x.message.starts_with("пробовали и по 1.4 — не продано: "), "{}", x.message);
}
