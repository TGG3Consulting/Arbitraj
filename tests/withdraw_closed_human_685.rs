//! Файл: tests/withdraw_closed_human_685.rs
//! Что делает: проверка механизма, не запись — решение 685, кто ещё может закончить ожидание: другой хозяин сделки, просьба человека (и
//! при ордере в полёте), отказ первого вывода после срока, перезапуск. И часть 2: покупок на бирже с закрытым выводом нет.
//! Кто вызывает: cargo test. От чего зависит: arb::core (relay, withdraw_closed*, closed_take, withdraw_block), tests/withdraw_closed_common.
mod deod_661_common;
mod exec_range_common;
mod withdraw_closed_common;

use arb::core::closed_take;
use arb::core::deal::Step;
use arb::core::types::Direction;
use arb::core::withdraw_block;
use arb::core::withdraw_closed::Mark;
use arb::gateway::errors::ErrorCode;
use chrono::{TimeDelta, Utc};
use deod_661_common::shop::Reply;
use deod_661_common::*;
use exec_range_common::*;
use withdraw_closed_common::door::Out;
use withdraw_closed_common::*;

fn alerts(c: &Case) -> usize {
    c.r.s.core.inner.alerts.lock().unwrap().len()
}

/// Кнопка уведомления: своя подпись, команда та же, что у закрытой продажи.
#[test]
fn the_button_has_its_own_label() {
    let (stop, take) = (arb::notify::acts::e::stop_wait(REST), arb::notify::acts::e::take_sale(REST));
    assert_eq!((stop.data.as_str(), stop.title.as_str()), (take.data.as_str(), "Решу сам"));
}

/// Сделку забрал другой хозяин: ожидание уходит без ордера, вывода и записи поверх.
#[test]
fn a_new_owner_ends_the_wait_silently() {
    alone(async {
        let c = case("owner", BETTER, 1).await;
        c.lock.shut(LONG);
        let core = c.r.s.core.clone();
        c.once_waiting(move || core.inner.deals.lock().unwrap().get_mut(REST).unwrap().step = Step::TakenOver);
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), alerts(&c)), ((Step::TakenOver, 0, 0), 0), "{t:#?}");
    });
}

/// Человек решает сам: сразу обычный алерт, ни ордера, ни вывода; второй раз просить уже не о чем. Дальше — обычная кнопка: одна продажа.
#[test]
fn the_human_can_stop_the_wait() {
    alone(async {
        let c = case("human", BETTER, 1).await;
        c.lock.shut(LONG);
        let core = c.r.s.core.clone();
        assert!(closed_take::take(&core, REST, "тест").is_err(), "сделки ещё нет");
        let asked = core.clone();
        c.once_waiting(move || assert!(closed_take::take(&asked, REST, "тест").unwrap().contains("ожидание прекращается")));
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), alerts(&c)), ((Step::WaitingHuman, 0, 0), 1), "{t:#?}");
        assert!(count(&t, "решить попросил человек (тест)") == 1, "{t:#?}");
        assert!(closed_take::take(&core, REST, "тест").unwrap_err().contains("уже не ждёт"));
        let id = core.inner.alerts.lock().unwrap().keys().next().unwrap().clone();
        arb::core::manual::sell_now(&core, &id, false, None).await.unwrap();
        for _ in 0..200 {
            if c.deal().step == Step::Closed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!((c.end(), alerts(&c)), ((Step::Closed, 0, 1), 0), "{:#?}", c.r.s.lines(REST));
    });
}

/// Просьба пришла, когда ордер уже ушёл: он доигрывает. Не исполнился — один алерт; исполнился — продано, алерта нет.
#[test]
fn a_flying_order_is_played_out_first() {
    alone(async {
        for (reply, end) in [(Reply::Empty, (Step::WaitingHuman, 0, 1)), (Reply::Fill, (Step::Closed, 0, 1))] {
            let c = case(&format!("flying-{reply:?}"), BETTER, 1).await;
            c.lock.shut(LONG);
            let core = c.r.s.core.clone();
            c.r.way.on("order bingx", Box::new(move || assert!(closed_take::take(&core, REST, "тест").is_ok())));
            let shop = c.r.s.bingx.clone();
            c.once_waiting(move || {
                shop.0.replies.lock().unwrap().push_back(reply);
                *shop.0.bids.lock().unwrap() = level(GOOD, "500000");
            });
            let t = c.r.sell(loss()).await;
            assert_eq!((c.end(), alerts(&c)), (end, usize::from(reply == Reply::Empty)), "{t:#?}");
        }
    });
}

/// Первый вывод после ожидания отклонён: сверка счетов, как у обычного первого вывода. Временное удержание монету не закрывает.
#[test]
fn a_refused_first_leg_goes_to_the_balance_check() {
    alone(async {
        for (code, open) in [(ErrorCode::WithdrawLocked, true), (ErrorCode::WithdrawRejected, false)] {
            let c = case(&format!("recovery-{open}"), BETTER, 1).await;
            c.lock.shut(SHUT);
            c.lock.plan(&[Out::Refuse(code)]);
            let t = c.r.sell(first_leg()).await;
            assert_eq!((c.end(), count(&t, WAITS)), ((Step::WaitingHuman, 1, 0), 1), "{t:#?}");
            assert!(c.r.s.core.inner.alerts.lock().unwrap().values().all(|(a, _)| a.balance_recovery.is_some()), "{t:#?}");
            assert_eq!(withdraw_block::check(&c.r.s.core, &first_leg().direction).is_ok(), open, "{code:?}");
        }
    });
}

/// Перезапуск во время ожидания: остановлена, в тексте — что ждала и что вывода не было; сама не продолжает.
#[test]
fn a_restart_stops_the_waiting_deal() {
    alone(async {
        let c = case("restart", BETTER, 1).await;
        let mut x = loss();
        x.step = Step::Stuck;
        x.withdraw_closed = Some(Box::new(Mark { again: false, until: Some(Utc::now() + TimeDelta::seconds(300)) }));
        arb::core::ledger::save(&c.r.s.core, &x).await;
        let s = restarted("683-685-restart", level(HERE, "500000")).await;
        let (x, t) = (s.saved(REST), s.lines(REST));
        assert_eq!((x.step, s.orders().len(), x.qty), (Step::Halted, 0, d(LEFT)), "{t:#?}");
        assert_eq!(count(&t, "вывод не отправлялся, но мог быть отправлен ордер продажи — сначала проверьте баланс"), 1, "{t:#?}");
    });
}

/// Часть 2: пока вывод закрыт, покупок на этой бирже нет, продажа на ней не задета; отказ — один и тот же текст; срок вышел — можно.
#[test]
fn no_purchase_where_the_withdrawal_is_closed() {
    alone(async {
        let c = case("entry", BETTER, 1).await;
        let core = &c.r.s.core;
        let dir = |a: &str, b: &str| Direction { asset: asset(), buy_on: v(a), sell_on: v(b), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
        let check = |a, b| withdraw_block::check(core, &dir(a, b));
        assert!(check("bingx", "poloniex").is_ok());
        c.lock.shut(LONG);
        let why = check("bingx", "bsc_dex").unwrap_err();
        for _ in 0..100 {
            assert_eq!(check("bingx", "bsc_dex").unwrap_err(), why);
        }
        assert!(check("bsc_dex", "bingx").is_ok() && check("poloniex", "bingx").is_ok());
        c.lock.open();
        assert!(check("bingx", "poloniex").is_ok(), "монета не закрыта, настройки не записаны");
    });
}
