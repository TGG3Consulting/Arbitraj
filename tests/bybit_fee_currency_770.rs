//! Файл: tests/bybit_fee_currency_770.rs
//! Что проверяет: решение 770 (сверка комиссий 29.12.2026): исполнение Bybit с ненулевым execFee без feeCurrency не теряет комиссию молча.
//! Адаптер ждёт названную монету до venue.order_final_wait_ms, затем отвечает «комиссия не подтверждена», как при несошедшемся количестве.
//! Ответы биржи составлены вручную: живого исполнения без feeCurrency в записях нет.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_pairs_common, band_688_common, cex_public_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
#[allow(dead_code)]
mod multicur_pairs_common;

use arb::core::types::{Side, TradeStatus};
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;

use band_688_common as bench;
use multicur_pairs_common::{BASE, Shop, coin, pair, replies, shop, symbol, three};

const V: &str = "bybit";
const FILLS: &str = "GET /v5/execution/list?";

/// Два исполнения ордера: у первого монета названа всегда, у второго — как задано.
fn fills(id: &str, second: Value) -> Option<(u16, Value)> {
    let mut b = json!({"orderId": id, "execId": "2", "execQty": "40"});
    b.as_object_mut().unwrap().extend(second.as_object().unwrap().clone());
    let list = json!([{"orderId": id, "execId": "1", "execQty": "60", "execFee": "0.06", "feeCurrency": "USDT"}, b]);
    Some((200, json!({"retCode": 0, "retMsg": "OK", "result": {"list": list}})))
}

/// Продажа 100 монет исполнена, в записи ордера cumFeeDetail пуст — адаптер читает исполнения.
async fn sold(test: &str, wait_ms: u64) -> (Shop, Receiver<MarketEvent>) {
    let s = shop(test, V).await;
    s.set("venue.order_final_wait_ms", json!(wait_ms)).await;
    let (rx, _, _) = s.subscribe(three(V), &["USDT", "USDC"]).await;
    replies::accept(&s.e, V);
    let f = replies::fact("USDT");
    let o = json!({"orderId": f.id, "orderLinkId": "", "symbol": symbol(V, coin(V), "USDT"), "side": "Sell", "orderStatus": "Filled",
                   "qty": "100", "cumExecQty": "100", "cumExecValue": f.sum, "cumFeeDetail": {}});
    s.e.srv.on("GET /v5/order/realtime?", Some((200, json!({"retCode": 0, "retMsg": "OK", "result": {"list": [o]}}))));
    (s, rx)
}

/// Монета второй комиссии так и не названа: «комиссия не подтверждена», а не сделка с частью комиссии.
#[tokio::test]
async fn fee_without_currency_is_not_lost() {
    let (s, _rx) = sold("fee-none", 60).await;
    s.e.srv.on(FILLS, fills(replies::fact("USDT").id, json!({"execFee": "0.04"})));
    let e = s.x.trade(s.ask(&pair(coin(V), BASE), Side::Sell)).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{}", e.message);
    assert!(e.message.contains("комиссия не подтверждена") && e.message.contains("feeCurrency"), "{}", e.message);
    assert!(s.e.srv.hits(FILLS) > 1, "исполнения перечитаны до конца ожидания");
}

/// Биржа назвала монету позже — комиссия целиком. Нулевая комиссия без монеты — не помеха: сразу итог.
#[tokio::test]
async fn late_currency_and_zero_fee_are_counted() {
    let id = replies::fact("USDT").id;
    let (s, _rx) = sold("fee-late", 20_000).await;
    s.e.srv.on(FILLS, fills(id, json!({"execFee": "0.04", "feeCurrency": ""})));
    s.e.srv.after(FILLS, id, FILLS, fills(id, json!({"execFee": "0.04", "feeCurrency": "USDT"})));
    let r = s.x.trade(s.ask(&pair(coin(V), BASE), Side::Sell)).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!((r.status, r.fees[0].asset.as_str(), r.fees[0].amount), (TradeStatus::Filled, "USDT", Decimal::new(10, 2)));
    let (s, _rx) = sold("fee-zero", 20_000).await;
    s.e.srv.on(FILLS, fills(id, json!({"execFee": "0"})));
    let r = s.x.trade(s.ask(&pair(coin(V), BASE), Side::Sell)).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!((r.fees[0].asset.as_str(), r.fees[0].amount, s.e.srv.hits(FILLS)), ("USDT", Decimal::new(6, 2), 1));
}
