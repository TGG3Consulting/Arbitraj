//! Файл: tests/band_venues_688.rs
//! Что проверяет: решение 688 на настоящих адаптерах 13 бирж (стенд tests/band_688_common): отказ по нижнему пределу цены — второй
//! ордер на то же количество по цене внутри предела; покупка, рыночная продажа, FOK, незаданный предел попыток — ровно один прежний
//! ордер; без числа и свежего стакана — исходный отказ; до первого ордера — ни одного нового запроса.
//! Тексты HTX, BingX, MEXC — по записям, остальное — проверка механизма, составлено по документации.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common,cex_public_common}, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;

use arb::core::op_error::OpError;
use arb::core::risk_count::counts;
use arb::core::types::{Side, TradeResult, TradeStatus};
use arb::gateway::errors::{ErrorCode, GatewayResult};
use band_688_common::*;
use serde_json::json;

/// Код отказа, который видит ядро: у Phemex и KuCoin — прежний OrderRejected (рыночного после него нет).
fn code(v: &str) -> ErrorCode {
    if ["phemex", "kucoin"].contains(&v) { ErrorCode::OrderRejected } else { ErrorCode::PriceOutOfRange }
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
        assert!(has(&all[0], &wire(v, c.worst)), "{v}: {all:#?}");
        match c.next {
            Some(price) => {
                assert_eq!(all.len(), 2, "{v}: {} {all:#?}", x.message);
                let sees = |x: &str| has(&all[1], &wire(v, x));
                assert!(sees(price) && sees(c.qty) && !sees(c.worst), "{v}: {all:#?}");
                assert!(x.message.starts_with(&format!("пробовали и по {price} — не продано: ")), "{v}: {}", x.message);
            }
            None => {
                assert_eq!(all.len(), 1, "{v}: {} {all:#?}", x.message);
                assert!(!x.message.contains("пробовали"), "{v}: {}", x.message);
            }
        }
        let asked = c.asks.map_or(0, |p| e.srv.hits(p));
        assert_eq!(asked, usize::from(c.asks.is_some()), "{v}: {:#?}", e.srv.all("GET "));
        // Число в отказе есть (Bitget, Bybit, OKX, HTX, BingX) или предела нет — цену у биржи не спрашиваем.
        if c.asks.is_none() {
            for path in ["/api/v2/spot/market/tickers", "/v5/market/price-limit", "/api/v5/public/price-limit", "/market/trade"] {
                assert_eq!(e.srv.hits(&format!("GET {path}")), 0, "{v}: {path}");
            }
        }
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
            "binance" | "bingx" | "bybit" | "kucoin" | "poloniex" => "FOK",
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
            "kucoin" => (200, json!({"code": "400100", "msg": "x"})),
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

/// XT: верхний предел продажи (F0502) и коды покупки (F0501, F0503) — один ордер, запросов нет; ticker/price не читается никогда.
#[tokio::test]
async fn xt_tunes_only_the_lower_limit() {
    for mc in ["ORDER_F0501", "ORDER_F0502", "ORDER_F0503"] {
        let e = env(&format!("xt-{mc}"), "xt", None, Some(3)).await;
        e.srv.on(case("xt").place, Some((200, json!({"rc": 1, "mc": mc, "ma": [], "result": null}))));
        let x = venue(&e, "xt").trade(ask("xt", Side::Sell)).await.unwrap_err();
        assert_eq!((orders(&e, "xt").len(), x.code), (1, ErrorCode::PriceOutOfRange), "{mc}");
        assert_eq!(e.srv.hits("GET "), 1, "только справочник: {:#?}", e.srv.all(""));
    }
    let e = env("xt-low", "xt", None, Some(3)).await;
    e.srv.on(case("xt").place, Some(refusal("xt")));
    venue(&e, "xt").trade(ask("xt", Side::Sell)).await.unwrap_err();
    assert_eq!(e.srv.hits("GET /v4/public/ticker"), 0, "{:#?}", e.srv.all(""));
}

/// KuCoin: код порога в ответе с HTTP 5XX — новый ордер не ставится и у биржи ничего не спрашивается.
#[tokio::test]
async fn kucoin_server_error_is_not_tuned() {
    let e = env("5xx", "kucoin", None, Some(3)).await;
    e.srv.on(case("kucoin").place, Some((503, refusal("kucoin").1)));
    let x = venue(&e, "kucoin").trade(ask("kucoin", Side::Sell)).await.unwrap_err();
    assert_eq!((orders(&e, "kucoin").len(), x.code), (1, ErrorCode::OrderRejected), "{}", x.message);
    assert!(notes(&e).await.is_empty(), "{}", x.message);
}

const RISK: &str = "EC_ReachRiskPriceLimit";

/// Bybit: ордер принят, его окончательная запись — `status`, `why`, исполнено 0 (СОСТАВЛЕНО ПО ДОКУМЕНТАЦИИ: Get Open & Closed Orders, enum
/// orderStatus и rejectReason). Как продать: лимитная, рыночная или покупка. Возвращает: итог, ордера, все запросы.
async fn bybit(name: &str, max: u64, status: &str, why: &str, how: &str) -> (GatewayResult<TradeResult>, Vec<String>, Vec<String>) {
    let v = "bybit";
    let e = env(name, v, None, Some(max)).await;
    e.srv.on(case(v).place, Some((200, json!({"retCode": 0, "retMsg": "OK", "result": {"orderId": "9"}, "time": 1}))));
    let order = json!({"orderId": "9", "orderStatus": status, "rejectReason": why, "side": "Sell", "qty": "100", "cumExecQty": "0",
                       "cumExecValue": "0", "avgPrice": ""});
    e.srv.on("GET /v5/order/realtime?", Some((200, json!({"retCode": 0, "retMsg": "OK", "time": 1, "result": {"list": [order]}}))));
    let limit = json!({"symbol": "CAKEUSDT", "buyLmt": "2.2", "sellLmt": "1.8", "ts": "1"});
    e.srv.on("GET /v5/market/price-limit?", Some((200, json!({"retCode": 0, "retMsg": "OK", "result": limit, "time": 1}))));
    let x = venue(&e, v);
    let r = match how {
        "market" => x.trade_market_sell(ask(v, Side::Sell)).await,
        "buy" => x.trade(ask(v, Side::Buy)).await,
        _ => x.trade(ask(v, Side::Sell)).await,
    };
    (r, orders(&e, v), e.srv.all(""))
}

fn limits(all: &[String]) -> usize {
    all.iter().filter(|l| l.contains("/v5/market/price-limit")).count()
}

/// Rejected и Cancelled с риск-пределом: новый ордер по sellLmt. Не вышло — ядро получает тот же код и ту же запись, что без подбора:
/// у Rejected — OrderRejected, у Cancelled — OrderNotFilled, «в сеть не ушло», не ошибка подряд, без пометки 683.
#[tokio::test]
async fn bybit_order_cut_by_the_risk_limit() {
    for (status, code) in [("Rejected", ErrorCode::OrderRejected), ("Cancelled", ErrorCode::OrderNotFilled)] {
        let (new, all, asked) = bybit(&format!("risk-{status}"), 3, status, RISK, "limit").await;
        let (old, one, off) = bybit(&format!("risk-off-{status}"), 0, status, RISK, "limit").await;
        let (new, old) = (new.unwrap_err(), old.unwrap_err());
        assert_eq!((all.len(), limits(&asked), one.len(), limits(&off)), (2, 1, 1, 0), "{status}: {all:#?}");
        assert!(has(&all[1], "1.8") && has(&all[1], "100"), "{status}: {all:#?}");
        assert_eq!((new.code, &new.raw, new.out_of_range), (code, &old.raw, false), "{status}");
        assert_eq!((old.code, old.out_of_range, old.raw.is_some()), (code, false, true), "{status}");
        assert_eq!(new.message, format!("пробовали и по 1.8 — не продано: {}", old.message));
        assert!(old.message.contains(RISK) && new.pending.is_none(), "{status}: {}", old.message);
        for e in [&new, &old] {
            let o = OpError::from(e);
            assert!(!o.sent && !o.cancelled && !o.out_of_range && o.code == Some(code), "{status}: {o:?}");
            assert!(!counts(e), "{status}: не ошибка площадки подряд");
        }
    }
}

/// Обычное «не исполнился», другая причина, покупка и рыночная продажа — один ордер, прежний итог Ok и ни одного лишнего запроса:
/// справочник, ордер, его состояние.
#[tokio::test]
async fn bybit_plain_zero_fill_is_unchanged() {
    for (name, why, how) in [
        ("none", "", "limit"),
        ("no-error", "EC_NoError", "limit"),
        ("no-qty", "EC_NoImmediateQtyToFill", "limit"),
        ("buy", RISK, "buy"),
        ("market", RISK, "market"),
    ] {
        let (r, all, asked) = bybit(name, 3, "Cancelled", why, how).await;
        assert_eq!((r.unwrap().status, all.len(), asked.len()), (TradeStatus::NotFilled, 1, 3), "{name}: {asked:#?}");
    }
    let (r, all, _) = bybit("other", 3, "Rejected", "EC_PostOnlyWillTakeLiquidity", "limit").await;
    assert_eq!((r.unwrap_err().code, all.len()), (ErrorCode::OrderRejected, 1));
    // Частичное исполнение и другой статус с той же причиной — не наш случай.
    let state = |status: &str, got: &str| json!({"orderStatus": status, "rejectReason": RISK, "cumExecQty": got});
    use arb::venues::bybit::trade::risk_cut;
    assert!(risk_cut("9", &state("Cancelled", "0")).is_some());
    for (status, got) in [("Cancelled", "40"), ("PartiallyFilledCanceled", "40"), ("Rejected", "0"), ("Cancelled", "")] {
        assert!(risk_cut("9", &state(status, got)).is_none(), "{status} {got}");
    }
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
    for v in ["binance", "gate", "mexc", "phemex", "xt"] {
        let (c, e) = (case(v), env("fail", v, None, Some(3)).await);
        e.srv.on(c.place, Some(refusal(v)));
        e.srv.on(c.asks.unwrap(), Some((500, json!({"code": -1, "msg": "x"}))));
        let x = venue(&e, v).trade(ask(v, Side::Sell)).await.unwrap_err();
        assert_eq!((orders(&e, v).len(), x.code), (1, code(v)), "{v}: {}", x.message);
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
    assert_eq!((found.filled_qty, found.request.qty, found.request.worst_price.get()), (d("40"), d("100"), d("1")));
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
