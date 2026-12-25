//! Файл: tests/return_dex_681.rs
//! Что делает: проверка механизма, не запись — решение 681, главный случай ATS целиком на живом ядре (стенд
//! tests/return_dex_681_common): монеты на кошельке DEX, возврат на MEXC не дождался чистого счёта, вывод не запрашивался.
//! Бот проверяет монеты на кошельке и один раз выбирает выход заново. Проверено только тестами.
//! Кто вызывает: cargo test. От чего зависит: arb::core (stuck, relay, return_again), tests/return_dex_681_common.
mod deod_661_common;
mod return_dex_681_common;

use std::sync::atomic::Ordering;

use arb::core::deal::Step;
use deod_661_common::shop::Shop;
use deod_661_common::*;
use return_dex_681_common::*;
use rust_decimal::Decimal;
use serde_json::json;

/// Сколько раз выход выбран заново.
fn again(t: &[String]) -> usize {
    t.iter().filter(|l| l.contains("Один раз выбираем выход заново")).count()
}

/// Количества ордеров на площадке.
fn sold(shop: &Shop) -> Vec<Decimal> {
    shop.0.orders.lock().unwrap().iter().map(|(r, _)| r.qty).collect()
}

/// Счёт биржи так и не чист: второе ожидание — одно чтение, вывода нет, всё продано на DEX по порогу одним ордером.
#[test]
fn coins_on_dex_are_sold_here_when_the_account_stays_busy() {
    big(async {
        let h = home("busy", LEFT, "0.0078", "0.0085").await;
        let t = run(&h.s, arrived()).await;
        assert_eq!(again(&t), 1, "{t:#?}");
        assert!(h.way.sent.lock().unwrap().is_empty(), "{t:#?}");
        assert_eq!((sold(&h.s.dex), sold(&h.mexc)), (vec![d(LEFT)], vec![]), "{t:#?}");
        assert_eq!(h.s.saved(REST).step, Step::Closed, "{t:#?}");
    });
}

/// Счёт стал чист к повторному выбору: ровно один вывод, одно чтение счёта перед ним, продажа там. Монет на кошельке
/// меньше учёта — едет и продаётся то, что есть.
#[test]
fn second_choice_sends_exactly_what_the_wallet_holds() {
    big(async {
        for (name, coin) in [("full", LEFT), ("less", "30000")] {
            let h = home(name, coin, "0.0078", "0.0085").await;
            *h.way.clears.lock().unwrap() = true;
            let t = run(&h.s, arrived()).await;
            assert_eq!(again(&t), 1, "{t:#?}");
            assert_eq!(*h.way.sent.lock().unwrap(), vec![d(coin)], "{t:#?}");
            assert_eq!((sold(&h.s.dex), sold(&h.mexc)), (vec![], vec![d(coin)]), "{t:#?}");
            assert_eq!(t.iter().any(|l| l.contains("На площадке 30000 из")), coin != LEFT, "{t:#?}");
            assert_eq!(h.s.saved(REST).step, Step::Closed, "{t:#?}");
        }
    });
}

/// Монет на кошельке нет: сделка остановлена, ни вывода, ни ордера.
#[test]
fn empty_wallet_halts_the_deal() {
    big(async {
        let h = home("empty", "0", "0.0078", "0.0085").await;
        let t = run(&h.s, arrived()).await;
        assert_eq!(h.s.saved(REST).step, Step::Halted, "{t:#?}");
        assert!(t.iter().any(|l| l.contains("монет на месте нет")), "{t:#?}");
        assert!(h.way.sent.lock().unwrap().is_empty() && sold(&h.s.dex).is_empty() && sold(&h.mexc).is_empty());
        assert_eq!(h.way.reads.load(Ordering::SeqCst), 0, "после проверки кошелька счёт биржи не читали");
    });
}

/// Перегон состоялся — право на повтор вернулось: на MEXC цена упала, перегон обратно на DEX сорвался до запроса, и выход
/// снова выбран заново. Вывод за всё время один.
#[test]
fn a_completed_relay_restores_the_second_choice() {
    big(async {
        let h = home("restored", LEFT, "0.0078", "0.0085").await;
        h.s.set("stuck.max_relays", None, json!(2)).await;
        *h.way.clears.lock().unwrap() = true;
        *h.way.after.lock().unwrap() = Some((level("0.0060", "1000000"), level("0.0085", "1000000")));
        let t = run(&h.s, arrived()).await;
        assert_eq!(again(&t), 2, "{t:#?}");
        assert_eq!(*h.way.sent.lock().unwrap(), vec![d(LEFT)], "{t:#?}");
        let x = h.s.saved(REST);
        assert_eq!((x.relays, x.at.clone(), x.step), (1, v("mexc"), Step::WaitingHuman), "{t:#?}");
        assert!(sold(&h.s.dex).is_empty() && sold(&h.mexc).is_empty(), "{t:#?}");
    });
}
