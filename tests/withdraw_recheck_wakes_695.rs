//! Файл: tests/withdraw_recheck_wakes_695.rs
//! Что делает: проверка механизма, не запись — решение 695, что будит сверку без кнопки и событий биржи: конец соседней сделки, конец ждавшего
//! действия человека, сорвавшаяся покупка. Частые предпроверки той же монеты — не будят. Хеш вывода соседа — withdraw_recheck_others_695.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common.
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use arb::core::coin_key::CoinKey;
use arb::core::deal::Step;
use arb::core::types::ManualAction;
use arb::core::{coin_ride, ledger, manual_wait};
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::*;
use withdraw_closed_common::GOOD;

const T: &str = "695-T";

/// Сосед — сделка «Вернуть боту»: покупки у неё нет, есть вложенное. Кончилась — сверка продолжает сама. Так же — когда исполнитель отпустил
/// сделку, которую вёл после покупки.
#[test]
fn the_end_of_a_neighbour_resumes_the_check() {
    alone(async {
        for name in ["returned", "released"] {
            let k = desk(&format!("end-{name}"), BETTER).await;
            k.c.here(level(GOOD, "500000"));
            let mut x = other(T, "1000", Step::Selling);
            if name == "returned" {
                x.buy = None;
            }
            k.put(x.clone()).await;
            k.spot(LEFT);
            k.refuse(refused(REST)).await;
            assert!(k.card(REST).await.contains("у других сделок 1000"));
            quiet().await;
            assert_eq!((k.step(REST), k.sent()), (Step::WaitingHuman, (0, 0)));
            x.qty = d("0");
            if name == "returned" {
                ledger::finish(k.core(), &mut x, Step::Closed, "составлено: продано").await;
            } else {
                k.put(x).await;
                coin_ride::release(k.core(), &CoinKey::of(&asset()), Some(T));
            }
            k.closed(REST).await;
            assert_eq!(k.sent(), (0, 1), "{name}: {:#?}", k.lines(REST));
        }
    });
}

/// Ждало действие по другой сделке монеты: повтор взял монету и кончился отказом (её монет на площадке нет), сделка не закрылась. Сверка всё
/// равно просыпается сама.
#[test]
fn a_retried_action_that_fails_wakes_the_check() {
    alone(async {
        let k = desk("retried", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        let mut x = other(T, "1000", Step::Halted);
        x.at = v("poloniex");
        k.put(x).await;
        let key = CoinKey::of(&asset());
        assert!(coin_ride::take(k.core(), &key));
        command(k.core(), ManualAction::SellHalted { deal_id: T.into(), net: None }).await.unwrap();
        assert_eq!(manual_wait::list(k.core()).len(), 1);
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        assert!(k.card(REST).await.contains("ваше действие с этой монетой"));
        quiet().await;
        assert_eq!(k.sent(), (0, 0));
        coin_ride::free_active(k.core(), &key);
        k.closed(REST).await;
        assert_eq!((k.sent(), k.step(T)), ((0, 1), Step::Halted), "{:#?}", k.lines(REST));
    });
}

/// Предпроверки той же монеты кончаются без сделки сотнями: сверка из-за них не читает счета, даже если кого-то ждёт. Покупка, которую она ждала,
/// сорвалась — читает и продолжает.
#[test]
fn prechecks_do_not_wake_the_check_but_a_failed_purchase_does() {
    alone(async {
        let k = desk("prechecks", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        let mut x = other(T, "0", Step::Buying);
        x.buy = None;
        k.put(x.clone()).await;
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        assert!(k.card(REST).await.contains("идёт покупка"));
        quiet().await;
        let (before, key) = (k.reads(), CoinKey::of(&asset()));
        for _ in 0..50 {
            assert!(coin_ride::take(k.core(), &key));
            coin_ride::release(k.core(), &key, None);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(k.reads(), before, "предпроверки читали счета");
        ledger::finish(k.core(), &mut x, Step::Closed, "составлено: покупка не исполнилась").await;
        k.closed(REST).await;
        assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
    });
}
