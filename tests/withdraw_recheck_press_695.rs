//! Файл: tests/withdraw_recheck_press_695.rs
//! Что делает: проверка механизма, не запись — решение 695, кнопки карточки: двойное нажатие и событие в тот же миг, «Продано вручную» посреди
//! чтения и перевода, повтор перевода кнопкой, запрос цены, очередь чтений без замка счёта.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common.
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use std::sync::Arc;
use std::time::Duration;

use arb::core::deal::Step;
use arb::core::types::ManualAction;
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::vault::Gate;
use recheck_695_common::*;
use withdraw_closed_common::GOOD;

/// Карточка есть, монеты уже на Spot, здесь в плюс: одно нажатие ведёт к одной продаже.
async fn ready(name: &str) -> Desk {
    let k = desk(name, BETTER).await;
    k.c.here(level(GOOD, "500000"));
    k.funding("0", LEFT);
    k.refuse(refused(REST)).await;
    k.card(REST).await;
    k.funding("0", "0");
    k.spot(LEFT);
    k
}

/// Два нажатия и событие баланса, пока идёт чтение: продолжение одно.
#[test]
fn two_presses_and_an_event_sell_once() {
    alone(async {
        let k = ready("double").await;
        let gate = Arc::new(Gate::default());
        *k.shelf.hold_read.lock().unwrap() = Some(gate.clone());
        let rest = async {
            gate.inside.notified().await;
            let open = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                gate.go.notify_one();
            };
            tokio::join!(k.press(REST), k.event(SHIFT, "0"), open).0
        };
        let (first, second) = tokio::join!(k.press(REST), rest);
        assert!(first.as_ref().unwrap().contains("ведёт её дальше"), "{first:?}");
        assert!(second.as_ref().unwrap().contains("уже завершена"), "{second:?}");
        k.closed(REST).await;
        quiet().await;
        assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
    });
}

/// Человек закрыл сделку, пока бот читал баланс: монеты на месте, но бот её уже не берёт.
#[test]
fn sold_by_hand_during_the_read_wins() {
    alone(async {
        let k = ready("sold-read").await;
        let gate = Arc::new(Gate::default());
        *k.shelf.hold_read.lock().unwrap() = Some(gate.clone());
        let human = async {
            gate.inside.notified().await;
            let r = k.sold(REST, "250").await;
            gate.go.notify_one();
            r
        };
        let (bot, human) = tokio::join!(k.press(REST), human);
        assert!(human.is_ok(), "{human:?}");
        assert!(bot.as_ref().unwrap().contains("уже завершена"), "{bot:?}");
        quiet().await;
        assert_eq!((k.step(REST), k.deal(REST).qty, k.sent()), (Step::Closed, d("0"), (0, 0)), "{:#?}", k.lines(REST));
    });
}

/// Человек закрыл сделку посреди перевода Funding → Spot: ответ перевода её не оживляет, продажи нет.
#[test]
fn sold_by_hand_during_the_move_stays_closed() {
    alone(async {
        let k = desk("sold-move", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        k.funding(LEFT, "0");
        let gate = Arc::new(Gate::default());
        *k.shelf.hold_move.lock().unwrap() = Some(gate.clone());
        k.refuse(refused(REST)).await;
        gate.inside.notified().await;
        let human = k.sold(REST, "250").await;
        gate.go.notify_one();
        assert!(human.is_ok(), "{human:?}");
        quiet().await;
        let x = k.deal(REST);
        assert_eq!((x.step, x.qty, k.sent(), k.moves().len()), (Step::Closed, d("0"), (0, 0), 1), "{:#?}", k.lines(REST));
        assert!(k.alert(REST).is_none());
        let saved = arb::core::persist::load::<arb::core::deal::Deal>(&k.core().inner.deps.db, "deal").await.unwrap();
        assert_eq!(saved.iter().find(|d| d.id == REST).unwrap().step, Step::Closed, "и в базе закрыта");
    });
}

/// Перевод отклонён: сам бот его не повторяет ни по событию, ни позже; кнопка — может.
#[test]
fn only_the_button_repeats_a_refused_move() {
    alone(async {
        let k = desk("move-again", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        k.funding(LEFT, "0");
        *k.shelf.deny_move.lock().unwrap() = true;
        k.refuse(refused(REST)).await;
        let card = k.card(REST).await;
        assert!(card.contains("повторит кнопка") && !card.contains("составлено"), "{card}");
        k.event(SHIFT, "0").await;
        quiet().await;
        assert_eq!((k.moves().len(), k.step(REST)), (1, Step::WaitingHuman));
        k.press(REST).await.unwrap();
        k.closed(REST).await;
        assert_eq!((k.moves().len(), k.sent()), (2, (0, 1)), "{:#?}", k.lines(REST));
    });
}

/// Не нашли — кнопка отвечает числами, карточка остаётся, нажать можно снова. Прочие действия по ней закрыты: они взяли бы то, что на Spot.
#[test]
fn a_failed_check_keeps_the_card_and_other_sales_shut() {
    alone(async {
        let k = desk("shut", BETTER).await;
        k.spot("0.5");
        k.refuse(refused(REST)).await;
        k.card(REST).await;
        for _ in 0..2 {
            let said = k.press(REST).await.unwrap_err();
            assert!(said.contains("не хватает 31344.97. Spot 0.5; Funding 0;"), "{said}");
        }
        let id = k.alert(REST).unwrap().id;
        assert!(k.core().sale_price_query(&format!("a.{id}")).await.is_err(), "цена по пыли не считается");
        assert!(command(k.core(), ManualAction::SellNow { alert_id: id.clone(), net: None }).await.is_err());
        assert!(command(k.core(), ManualAction::TakeOver { alert_id: id }).await.is_err());
        assert_eq!((k.step(REST), k.sent()), (Step::WaitingHuman, (0, 0)));
    });
}

/// Сверка ждёт своё место в очереди чтений без замка счёта: докупка читает баланс перед выводом сразу.
#[test]
fn waiting_in_the_queue_does_not_hold_the_account() {
    alone(async {
        let k = desk("queue", BETTER).await;
        k.refuse(refused(REST)).await;
        k.card(REST).await;
        let before = k.reads();
        let top_up = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let (at, coin) = (v("bingx"), asset());
            let guard = arb::core::credit_lock::fact(&at, &coin);
            let free = tokio::time::timeout(Duration::from_millis(300), guard).await.is_ok();
            (free, k.reads())
        };
        let (_, (free, reads)) = tokio::join!(k.press(REST), top_up);
        assert!(free, "замок занят, пока сверка ждёт очередь");
        assert_eq!(reads, before, "сверка в этот миг ещё ждала");
        assert_eq!(k.reads(), before + 1);
    });
}
