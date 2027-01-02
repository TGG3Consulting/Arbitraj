//! Файл: tests/withdraw_recheck_limit_695.rs
//! Что делает: проверка механизма, не запись — решение 695, предел «второй вывод — последний»: он только для автоматики. Второй вывод отклонён
//! по частоте запросов — «Продать и перегнать» и продажа по запросу цены у человека работают; у другой площадки предела нет.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common.
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use arb::core::deal::{Deal, Step};
use arb::core::op_error::OpError;
use arb::core::types::{Direction, ManualAction};
use arb::core::withdraw_refused::{by_venue, mark_at, refused as shut};
use arb::gateway::errors::ErrorCode;
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::*;
use serde_json::json;
use withdraw_closed_common::door::Out;

/// Автоматика использовала второй вывод (частота запросов), здесь убыток выше порога — сделка ждёт человека с обычным алертом. `more` — сколько
/// следующих выводов биржа отклонит так же. Возвращает: стенд и id алерта.
async fn stopped(name: &str, x: Deal, more: usize) -> (Desk, String) {
    let k = desk(name, BETTER).await;
    k.c.r.s.set("notify.dialog_ttl_s", None, json!(60)).await;
    k.c.r.settled().await;
    k.c.here(level("0.0050", "500000"));
    k.spot(LEFT);
    k.c.lock.plan(&vec![Out::Limit(None); more + 1]);
    k.refuse(x).await;
    until("обычный алерт", || k.alert(REST).is_some_and(|a| a.balance_recovery.is_none())).await;
    assert_eq!((k.step(REST), k.sent()), (Step::WaitingHuman, (1, 0)), "{:#?}", k.lines(REST));
    let x = k.deal(REST);
    assert!(shut(&x, &v("bingx")) && !by_venue(&x, &v("bingx")), "предел автоматики, а не отказ биржи");
    let id = k.alert(REST).unwrap().id;
    (k, id)
}

/// Запрос цены: кнопка продажи на другой площадке. Её нет — тест падает с текстом ответа.
async fn away(k: &Desk, record: &str) -> ManualAction {
    let reply = k.core().sale_price_query(record).await.unwrap();
    reply.away.unwrap_or_else(|| panic!("{}", reply.text))
}

/// «Продать и перегнать»: монеты уходят на площадку дороже и продаются там.
#[test]
fn the_button_still_relays_after_the_limit() {
    alone(async {
        let (k, id) = stopped("limit-button", refused(REST), 0).await;
        command(k.core(), ManualAction::SellNowReturn { alert_id: id, net: None }).await.unwrap();
        k.closed(REST).await;
        assert_eq!((k.sent(), k.c.r.there()), ((2, 0), vec![landed()]), "{:#?}", k.lines(REST));
    });
}

/// Продажа по запросу цены: первая попытка человека тоже отклонена по частоте — сделка остановлена, но другую площадку можно выбрать снова.
#[test]
fn a_priced_sale_can_be_tried_again() {
    alone(async {
        // Куплено на poloniex: выручку оттуда везти не надо — сети USDT в стенде нет, и цена с возвратом не посчиталась бы.
        let mut x = refused(REST);
        x.direction = Direction { asset: asset(), buy_on: v("poloniex"), sell_on: v("bingx"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
        let (k, id) = stopped("limit-price", x, 1).await;
        let choice = away(&k, &format!("a.{id}")).await;
        command(k.core(), choice).await.unwrap();
        until("остановлена", || k.step(REST) == Step::Halted).await;
        assert_eq!(k.sent(), (2, 0), "{:#?}", k.lines(REST));
        let choice = away(&k, &format!("d.{REST}")).await;
        command(k.core(), choice).await.unwrap();
        k.closed(REST).await;
        assert_eq!((k.sent(), k.c.r.there()), ((3, 0), vec![landed()]), "{:#?}", k.lines(REST));
    });
}

/// Сделка уже уехала с BingX: отказ другой площадки по частоте предела не ставит, перегон с неё не закрыт. На самой BingX до отъезда — ставит,
/// а настоящий отказ биржи закрывает вывод и кнопке.
#[test]
fn the_limit_belongs_to_the_first_venue_only() {
    alone(async {
        let k = desk("limit-moved", BETTER).await;
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        k.closed(REST).await;
        let mut x = k.deal(REST);
        assert!(x.withdraw_retried && !x.transfers.is_empty() && x.at == v("poloniex"));
        let e = |code| OpError { code: Some(code), ..OpError::from("составлено по контракту".to_string()) };
        assert!(!mark_at(k.core(), &mut x, &v("poloniex"), &e(ErrorCode::RateLimited)));
        assert!(!x.withdraw_spent && x.withdraw_refused.is_empty() && !shut(&x, &v("poloniex")));
        let mut y = refused(REST);
        (y.withdraw_refused, y.withdraw_retried) = (vec![], true);
        assert!(mark_at(k.core(), &mut y, &v("bingx"), &e(ErrorCode::RateLimited)));
        assert!(shut(&y, &v("bingx")) && !by_venue(&y, &v("bingx")));
        assert!(mark_at(k.core(), &mut y, &v("bingx"), &e(ErrorCode::WithdrawRejected)) && by_venue(&y, &v("bingx")));
    });
}
