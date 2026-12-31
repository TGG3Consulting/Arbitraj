//! Файл: tests/bybit_fee_currency_770.rs
//! Что проверяет: решение 770 (сверка комиссий 29.12.2026; критик П8.1, О4): исполнение Bybit с ненулевым execFee без feeCurrency не теряет
//! комиссию молча и не держит сделку: поток не назвал монету — сразу REST; не назвал и он — факт с пустым тикером.
//! Ответы биржи составлены вручную: живого исполнения без feeCurrency в записях нет.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_pairs_common, band_688_common, cex_public_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::core::types::{Fee, Side, TradeStatus};
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;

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

fn split(fees: &[Fee]) -> Vec<(&str, Decimal)> {
    fees.iter().map(|f| (f.asset.as_str(), f.amount)).collect()
}

/// Исполнения читает REST, монета второй комиссии не названа: факт сразу — исполнено, цена, обе комиссии, вторая — без монеты (ядро пометит «не
/// учтена»). Названа — комиссия целиком; нулевая без монеты — не помеха.
#[tokio::test]
async fn fee_without_currency_is_a_fact() {
    let id = replies::fact("USDT").id;
    let (six, four) = (Decimal::new(6, 2), Decimal::new(4, 2));
    for (n, second, want) in [
        ("none", json!({"execFee": "0.04"}), vec![("USDT", six), ("", four)]),
        ("empty", json!({"execFee": "0.04", "feeCurrency": ""}), vec![("USDT", six), ("", four)]),
        ("named", json!({"execFee": "0.04", "feeCurrency": "USDT"}), vec![("USDT", six + four)]),
        ("zero", json!({"execFee": "0"}), vec![("USDT", six)]),
    ] {
        let (s, _rx) = sold(&format!("fee-{n}"), 20_000).await;
        s.e.srv.on(FILLS, fills(id, second));
        let r = s.x.trade(s.ask(&pair(coin(V), BASE), Side::Sell)).await.unwrap_or_else(|e| panic!("{n}: {}", e.message));
        assert_eq!((r.status, split(&r.fees), s.e.srv.hits(FILLS)), (TradeStatus::Filled, want, 1), "{n}");
    }
}

/// Количество исполнений не сошлось с ордером — по-прежнему ждём до срока и отвечаем «комиссия не подтверждена».
#[tokio::test]
async fn unmatched_quantity_still_waits() {
    let (s, _rx) = sold("fee-short", 60).await;
    s.e.srv.on(FILLS, fills("другой", json!({"execFee": "0.04", "feeCurrency": "USDT"})));
    let e = s.x.trade(s.ask(&pair(coin(V), BASE), Side::Sell)).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{}", e.message);
    assert!(s.e.srv.hits(FILLS) > 1);
}

/// Исполнения пришли потоком. Монета названа — REST не спрашивают; не названа — один запрос REST сразу, а не конец ожидания (20 с): он знает —
/// его ответ, не знает, отстал или не ответил — факт потока.
#[tokio::test]
async fn unnamed_fee_of_stream_asks_rest_once() {
    let (six, four) = (Decimal::new(6, 2), Decimal::new(4, 2));
    let unnamed = vec![("USDT", six), ("", four)];
    let second = |x: Value| fills("o1", x);
    let rows = |x: Option<(u16, Value)>| x.unwrap().1["result"]["list"].as_array().unwrap().clone();
    for (n, stream, rest, want, asked) in [
        ("named", json!({"execFee": "0.04", "feeCurrency": "USDT"}), None, vec![("USDT", six + four)], 0),
        ("rest", json!({"execFee": "0.04"}), second(json!({"execFee": "0.04", "feeCurrency": "USDT"})), vec![("USDT", six + four)], 1),
        ("nobody", json!({"execFee": "0.04"}), second(json!({"execFee": "0.04"})), unnamed.clone(), 1),
        ("late", json!({"execFee": "0.04"}), Some((200, json!({"retCode": 0, "retMsg": "OK", "result": {"list": []}}))), unnamed.clone(), 1),
        ("silent", json!({"execFee": "0.04"}), Some((500, json!({}))), unnamed.clone(), 1),
    ] {
        let keys = [("bybit.api_key", "k"), ("bybit.api_secret", "s")];
        let e = lost::env(&format!("770-stream-{n}"), V, &keys, &[("venue.my_trades_limit", json!(50)), ("venue.recv_window_ms", json!(5000)), ("venue.order_final_wait_ms", json!(20_000))]).await;
        let ctx = crate::ctx_619!(bybit, e, taps, private);
        rows(second(stream)).iter().for_each(|f| ctx.private.put_fill(f));
        e.srv.on(FILLS, rest);
        let t = std::time::Instant::now();
        let got = arb::venues::bybit::fills::commission(&ctx, "o1", Decimal::ONE_HUNDRED, &json!({"cumFeeDetail": {}})).await;
        let got = got.unwrap_or_else(|e| panic!("{n}: {}", e.message));
        assert_eq!(split(&got), want, "{n}");
        assert!(t.elapsed().as_secs() < 10, "{n}: не ждали конца");
        assert_eq!(e.srv.hits(FILLS).min(1), asked, "{n}");
    }
}
