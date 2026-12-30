//! Файл: tests/multicur_order_once_770.rs
//! Что проверяет: решение 770, П2.4 — ордер со своим ID от ядра: с одним ID — один ордер; между записью ID и отправкой ни запроса справочника, ни другого
//! количества; рыночной продажи с ID от ядра нет; после перезапуска ордер находится по записи, сделанной до отправки. Настоящие адаптеры 13 бирж ходят в
//! локальный сервер, ответы составлены по документации.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use std::time::Duration;

use arb::core::types::{Pair, Side, TradeRequest, TradeStatus};
use arb::gateway::errors::ErrorCode;
use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, Shop, coin, listing, listing_path, other_id, pair, replies, row, shop, swap_row};
use rust_decimal::Decimal;
use serde_json::json;

fn on(v: &str) -> Pair {
    pair(coin(v), BASE)
}

/// Запросы после первых n: строка запроса и тело.
fn since(s: &Shop, n: usize) -> Vec<String> {
    s.e.srv.frames().into_iter().skip(n).map(|(h, b)| format!("{} {b}", h.lines().next().unwrap())).collect()
}

/// Справочник пар стал старше срока.
async fn expire(s: &Shop) {
    s.set("venue.symbols_refresh_s", json!(1)).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
}

/// Отказ по цене: обычная продажа ставит второй ордер внутри предела (решение 688), ордер со своим ID — один.
#[tokio::test]
async fn one_id_is_one_order() {
    for v in bench::ALL.into_iter().filter(|v| *v != "coinex") {
        let e = bench::env("770-one", v, None, Some(3)).await;
        e.srv.on(bench::case(v).place, Some(bench::refusal(v)));
        let x = bench::venue(&e, v);
        let ask = || bench::ask(v, Side::Sell);
        let id = if v == "poloniex" { "17986000000000001" } else { "b123456789d770" };
        assert!(x.trade(TradeRequest { client_id: Some(id.into()), ..ask() }).await.is_err(), "{v}: без справочника ордера нет");
        assert!(bench::orders(&e, v).is_empty(), "{v}");
        let (req, _) = x.prepare_order(ask()).await.unwrap_or_else(|e| panic!("{v}: {e:?}"));
        assert!(x.trade(req).await.is_err(), "{v}");
        assert_eq!(bench::orders(&e, v).len(), 1, "{v}");
        assert!(x.trade(ask()).await.is_err(), "{v}");
        let usual = bench::orders(&e, v).len() - 1;
        assert!(usual > usize::from(bench::case(v).next.is_some()), "{v}: обычных {usual}");
    }
}

/// Poloniex просит уменьшить объём: обычная продажа ставит половину (решение 686), ордер со своим ID — один, целиком.
#[tokio::test]
async fn one_id_is_not_divided() {
    let e = bench::env("770-cut", "poloniex", None, Some(3)).await;
    let no = json!({"code": 21356, "message": "Order size would cause too much price movement. Reduce order size."});
    e.srv.on(bench::case("poloniex").place, Some((400, no)));
    let x = bench::venue(&e, "poloniex");
    let ask = || bench::ask("poloniex", Side::Sell);
    let (req, _) = x.prepare_order(ask()).await.unwrap();
    assert!(x.trade(req).await.is_err());
    assert_eq!(bench::orders(&e, "poloniex").len(), 1);
    assert!(x.trade(ask()).await.is_err());
    assert!(bench::orders(&e, "poloniex").len() > 2, "обычная продажа делится, как раньше");
}

/// Ответ на ордер потерян: второго ордера адаптер не ставит. Процесс перезапущен: новый адаптер находит ордер по записи prepare_order, а не по ошибке trade.
#[tokio::test]
async fn lost_order_is_found_by_saved_record() {
    for v in MULTI {
        let s = shop("saved", v).await;
        replies::lose(&s.e, v);
        let (mut req, mut saved) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        req.client_id = saved.client_id.as_deref().map(other_id);
        saved.client_id = req.client_id.clone();
        let e = s.x.trade(req.clone()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{v}: {}", e.message);
        assert_eq!(s.orders().len(), 1, "{v}: второго ордера нет");
        assert!(s.orders()[0].contains(saved.client_id.as_deref().unwrap()), "{v}: {}", s.orders()[0]);
        assert_eq!(e.pending.unwrap().client_id, saved.client_id, "{v}");
        replies::known(&s.e, v, "USDT", saved.client_id.as_deref().unwrap());
        let next = bench::venue(&s.e, v);
        // Справочник нового процесса: его прочтёт подписка, здесь — подготовка другого ордера.
        next.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        let r = next.resolve_trade(req, &saved).await.unwrap_or_else(|e| panic!("{v}: {}", e.message)).expect(v);
        assert_eq!((r.status, r.venue_ref.as_str()), (TradeStatus::Filled, replies::fact("USDT").id), "{v}");
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}

/// Срок справочника истёк между записью ID и ордером: ордер обмена уходит сразу, обычный перечитывает справочник, как раньше. Пары в памяти нет — отказ без
/// единого запроса.
#[tokio::test]
async fn expired_listing_does_not_delay_the_order() {
    for v in MULTI {
        let s = shop("expired", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        expire(&s).await;
        let n = s.e.srv.frames().len();
        let _ = s.x.trade(req.clone()).await;
        assert!(since(&s, n)[0].starts_with(bench::case(v).place), "{v}: {}", since(&s, n)[0]);
        let n = s.e.srv.frames().len();
        let _ = s.x.trade(s.ask(&on(v), Side::Buy)).await;
        // Binance вместе со справочником читает счёт — порядок запросов до ордера не важен.
        let usual = since(&s, n);
        let first = |start: &str| usual.iter().position(|l| l.starts_with(start));
        assert!(first(listing_path(v)).is_some_and(|at| Some(at) < first(bench::case(v).place)), "{v}, обычный: {usual:?}");
        let n = s.e.srv.frames().len();
        assert!(bench::venue(&s.e, v).trade(req).await.is_err(), "{v}");
        assert!(since(&s, n).is_empty(), "{v}: {:?}", since(&s, n));
    }
}

/// По нынешним правилам пары ушло бы не то количество, что записано с ID: ордера нет. Обычный ордер округляется, как раньше.
#[tokio::test]
async fn other_quantity_is_not_sent() {
    for v in MULTI {
        let s = shop("quantity", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Buy)).await.unwrap();
        let qty = req.qty + Decimal::new(123, 12);
        let e = s.x.trade(TradeRequest { qty, ..req.clone() }).await.unwrap_err();
        assert!(e.code == ErrorCode::OrderRejected && e.message.contains("ордер не отправлен"), "{v}: {e:?}");
        assert!(s.orders().is_empty(), "{v}");
        let _ = s.x.trade(TradeRequest { qty, client_id: None, ..req }).await;
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}

/// Биржа сменила шаг количества между записью ID и ордером, справочник за это время перечитан: ордера нет.
#[tokio::test]
async fn changed_step_stops_the_order() {
    let v = "gate";
    let s = shop("step", v).await;
    let ask = || TradeRequest { qty: Decimal::new(1005, 1), ..s.ask(&on(v), Side::Buy) };
    let (req, _) = s.x.prepare_order(ask()).await.unwrap();
    assert_eq!(req.qty, Decimal::new(1005, 1));
    let mut coarse = row(v, coin(v), "USDT");
    coarse["amount_precision"] = json!(0);
    listing(&s.e, v, vec![coarse, row(v, coin(v), "USDC"), swap_row(v)]);
    expire(&s).await;
    let (other, _) = s.x.prepare_order(ask()).await.unwrap();
    assert_eq!(other.qty, Decimal::ONE_HUNDRED);
    let e = s.x.trade(req).await.unwrap_err();
    assert!(e.code == ErrorCode::OrderRejected && e.message.contains("100.5"), "{e:?}");
    assert!(s.orders().is_empty());
}

/// Рыночная продажа с ID от ядра: отказ без единого запроса. Без него — прежняя рыночная продажа.
#[tokio::test]
async fn market_sale_refuses_own_id() {
    for v in MULTI {
        let s = shop("market", v).await;
        let (req, _) = s.x.prepare_order(s.ask(&on(v), Side::Sell)).await.unwrap();
        let n = s.e.srv.frames().len();
        let e = s.x.trade_market_sell(req.clone()).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::NotApplicable, "{v}: {e:?}");
        assert!(since(&s, n).is_empty(), "{v}: {:?}", since(&s, n));
        let _ = s.x.trade_market_sell(TradeRequest { client_id: None, ..req }).await;
        assert_eq!(s.orders().len(), 1, "{v}");
    }
}
