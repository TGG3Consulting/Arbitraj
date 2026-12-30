//! Файл: tests/multicur_order_id_770.rs
//! Что проверяет: решение 770, П2.4 (проект 6.3, 6.6) — ордер со своим ID от ядра у 13 бирж: ID в ордере тот же, что в «чем найти» до отправки; с одним ID — один
//! ордер; ответ «такой ID уже есть» — не отказ; срок у ордера обмена Kraken и Gate; обычный ордер — прежний; сроки доказательства «ордера не было».
//! Настоящие адаптеры ходят в локальный сервер, ответы бирж составлены по документации (ссылки — errors.rs биржи).
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::core::types::{Side, TradeRequest};
use arb::gateway::errors::ErrorCode;
use arb::gateway::order_proof::OrderProof;
use band_688_common as bench;
use multicur_pairs_common::{MULTI, Shop, coin, named, pair, shop, swap, three};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const GATE_TIME: &str = "x-gate-exptime";

async fn open(test: &str, v: &'static str) -> Shop {
    let s = shop(test, v).await;
    let _ = s.subscribe(three(v), &["USDT", "USDC"]).await;
    s
}

fn swap_ask(s: &Shop) -> TradeRequest {
    s.ask(&swap(s.v), Side::Buy)
}

/// Готовый запрос обмена: ID и количество — те же, что в «чем найти»; ордера ещё нет. Потом ордер уходит ровно с этим ID.
#[tokio::test]
async fn own_id_is_saved_before_the_order() {
    for v in MULTI {
        let s = open("own-id", v).await;
        let (req, found) = s.x.prepare_order(swap_ask(&s)).await.unwrap_or_else(|e| panic!("{v}: {e:?}"));
        assert!(s.orders().is_empty(), "{v}: ордера ещё нет");
        let id = found.client_id.clone().unwrap();
        assert_eq!((&req.client_id, Some(req.qty), &found.cash), (&found.client_id, found.sent_qty, &req.cash), "{v}");
        assert!(found.symbol.is_some(), "{v}");
        let _ = s.x.trade(req.clone()).await;
        let sent = s.orders();
        assert_eq!(sent.len(), 1, "{v}: {sent:?}");
        assert!(sent[0].contains(&id), "{v}: {id} нет в {}", sent[0]);
        // Обычный ордер — со своим ID, каждый раз новым.
        let _ = s.x.trade(swap_ask(&s)).await;
        assert!(!s.orders()[1].contains(&id), "{v}: {}", s.orders()[1]);
    }
}

/// Поля ордера без ID, срока, метки времени и подписи: ордер обмена и обычный — один и тот же ордер. Срок — только у ордера обмена Kraken и Gate.
#[tokio::test]
async fn only_swap_order_has_deadline() {
    for v in MULTI {
        let s = open("deadline", v).await;
        let (req, _) = s.x.prepare_order(swap_ask(&s)).await.unwrap();
        let from = chrono::Utc::now().timestamp();
        let _ = s.x.trade(req).await;
        let _ = s.x.trade(swap_ask(&s)).await;
        let sent = s.orders();
        let timed: Vec<bool> = sent.iter().map(|o| o.contains("deadline=")).collect();
        assert_eq!(timed, [v == "kraken", false], "{v}: {sent:?}");
        let place = bench::case(v).place;
        let heads = s.e.srv.heads(place, GATE_TIME);
        assert_eq!(heads.iter().map(Option::is_some).collect::<Vec<_>>(), [v == "gate", false], "{v}");
        let left = |t: i64| (30..=60).contains(&(t - from));
        if let Some(ms) = &heads[0] {
            assert!(left(ms.parse::<i64>().unwrap() / 1000), "{ms}");
        }
        if v == "kraken" {
            let at = sent[0].split("deadline=").nth(1).unwrap().split(['&', ' ']).next().unwrap().replace("%3A", ":");
            assert!(left(chrono::DateTime::parse_from_rfc3339(&at).unwrap().timestamp()), "{at}");
        }
        let names = |o: &str| -> Vec<String> {
            let line = o.split(' ').nth(1).unwrap().split_once('?').map_or("", |x| x.1);
            let body = o.splitn(4, ' ').nth(3).unwrap_or("");
            let form = if body.starts_with('{') { "" } else { body };
            let mut all: Vec<String> = [line, form].iter().flat_map(|x| x.split('&')).filter_map(|x| x.split_once('=')).map(|x| x.0.to_string()).collect();
            if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(body) {
                all.extend(m.keys().cloned());
            }
            all.retain(|k| k != "deadline");
            all
        };
        assert!(names(&sent[1]).len() >= 5, "{v}: {}", sent[1]);
        assert_eq!(names(&sent[0]), names(&sent[1]), "{v}");
    }
}

/// Отказ «такой свой ID уже есть».
fn duplicate(v: &str) -> Option<(u16, Value)> {
    Some(match v {
        "bybit" => (200, json!({"retCode": 170141, "retMsg": "Duplicate clientOrderId", "result": {}, "time": 1})),
        "kucoin" => (200, json!({"code": "102426", "msg": "Duplicate user-defined unique order ID"})),
        "phemex" => (200, json!({"code": 11085, "msg": "TE_CL_ORD_ID_DUPLICATE", "data": null})),
        "poloniex" => (400, json!({"code": 21312, "message": "Client orderId already exists"})),
        "okx" => (200, json!({"code": "1", "msg": "", "data": [{"ordId": "", "clOrdId": "x", "sCode": "51016", "sMsg": "Client order ID already exists."}]})),
        "bitget" => (400, json!({"code": "43118", "msg": "clientOrderId duplicate", "data": null})),
        "htx" => (200, json!({"status": "error", "err-code": "invalid-client-order-id", "err-msg": "duplicate", "data": null})),
        _ => return None,
    })
}

/// Обмен узнаёт, что ордер с этим ID уже есть; у обычного ордера тот же ответ — прежний отказ.
#[tokio::test]
async fn duplicate_code_means_exists() {
    let mut seen = 0;
    for v in MULTI {
        let Some(no) = duplicate(v) else { continue };
        seen += 1;
        let s = open("duplicate", v).await;
        s.e.srv.on(bench::case(v).place, Some(no));
        let (req, _) = s.x.prepare_order(swap_ask(&s)).await.unwrap();
        let e = s.x.trade(req).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::DuplicateOrderId, "{v}: {e:?}");
        let e = s.x.trade(swap_ask(&s)).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::OrderRejected, "{v}: {e:?}");
        assert_eq!(s.orders().len(), 2, "{v}");
    }
    assert_eq!(seen, 7);
}

/// Отказ по цене: обычная продажа ставит второй ордер внутри предела (решение 688), ордер со своим ID — один.
#[tokio::test]
async fn one_id_is_one_order() {
    for v in bench::ALL.into_iter().filter(|v| *v != "coinex") {
        let e = bench::env("770-one", v, None, Some(3)).await;
        let place = bench::case(v).place;
        e.srv.on(place, Some(bench::refusal(v)));
        let req = TradeRequest { client_id: Some("b123456789d770".into()), ..bench::ask(v, Side::Sell) };
        assert!(bench::venue(&e, v).trade(req).await.is_err(), "{v}");
        assert_eq!(bench::orders(&e, v).len(), 1, "{v}");
    }
}

/// Перед записью ID биржу спрашивают только Bybit (предел цены) и HTX (номер счёта). Не ответила — ошибка, ордера нет.
#[tokio::test]
async fn prepare_failure_leaves_ready() {
    for (v, path) in [("bybit", "GET /v5/market/price-limit"), ("htx", "GET /v1/account/accounts")] {
        let s = open("prepare", v).await;
        if v == "bybit" {
            s.set("venue.price_limit_check", json!(true)).await;
        }
        s.e.srv.on(path, Some((500, json!({}))));
        let e = s.x.prepare_order(swap_ask(&s)).await.err().unwrap_or_else(|| panic!("{v}: подготовлено без ответа {path}"));
        assert_ne!(e.code, ErrorCode::OutcomeUnknown, "{v}: {e:?}");
        assert!(s.orders().is_empty() && s.e.srv.hits(path) > 0, "{v}");
    }
}

/// Сроки — таблица 6.6 проекта: окно, опережение часов, память ID. Биржа, где сроки не подтверждены, — без значения.
#[tokio::test]
async fn proof_table_matches_docs() {
    let min = |n: u64| n * 60;
    for v in MULTI {
        let e = bench::env("770-proof", v, None, None).await;
        let want = match v {
            "binance" => Some((60, 60, 90 * 24)),
            "bingx" => Some((5, 5, 2)),
            // venue.recv_window_ms стенда — 5000.
            "bybit" => Some((5, 1, 24)),
            "htx" => Some((min(5), min(5), 2)),
            "kucoin" => Some((60, 5, 48)),
            "mexc" => Some((60, 60, 7 * 24)),
            "okx" => Some((30, 30, 2)),
            _ => None,
        };
        assert_eq!(bench::venue(&e, v).order_proof(), want.map(|(w, l, m)| OrderProof::new(w, l, m)), "{v}");
    }
}

/// Количество готового ордера — уже по шагу пары: в базу ложится то, что уйдёт.
#[tokio::test]
async fn prepared_quantity_is_rounded() {
    let s = open("round", "gate").await;
    let on = pair(coin("gate"), named("USDC"));
    let asked = Decimal::new(100_123_456_789, 9);
    let (req, found) = s.x.prepare_order(TradeRequest { qty: asked, ..s.ask(&on, Side::Sell) }).await.unwrap();
    assert!(req.qty < asked && Some(req.qty) == found.sent_qty, "{}", req.qty);
    let _ = s.x.trade(req.clone()).await;
    assert!(s.orders()[0].contains(&format!("\"amount\":\"{}\"", req.qty.normalize())), "{}", s.orders()[0]);
}
