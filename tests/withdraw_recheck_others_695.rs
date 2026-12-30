//! Файл: tests/withdraw_recheck_others_695.rs
//! Что делает: проверка механизма, не запись — решение 695 при других сделках той же монеты: две равные (числа — GLMR, решение 515), монеты едут
//! на биржу, покупка в полёте, докупка перед выводом и после его хеша, неизвестный исход чужой продажи. Чужие монеты не берутся.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common.
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use arb::core::deal::{Deal, Step};
use arb::core::manual_own::stop_wait;
use arb::core::types::*;
use chrono::Utc;
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::*;
use withdraw_closed_common::GOOD;

/// Количество каждой из двух сделок GLMR.
const G: &str = "1870.128";
const T: &str = "695-T";

/// Сделка на G монет, здесь в плюсе.
fn glmr(id: &str) -> Deal {
    let mut x = refused(id);
    (x.qty, x.invested, x.spent) = (d(G), d("10"), d("0"));
    x
}

/// Монет на двоих осталось на одну: не берёт ни одна, каждая карточка называет вторую. Одну закрыли — вторая продолжает сама.
#[test]
fn two_equal_deals_share_the_coins_of_one() {
    alone(async {
        let k = desk("glmr-one", BETTER).await;
        k.funding(G, "0");
        k.put(glmr(T)).await;
        k.refuse(glmr(REST)).await;
        k.refuse(glmr(T)).await;
        assert!(k.card(REST).await.contains(T) && k.card(T).await.contains(REST));
        assert_eq!((k.moves(), k.sent()), (vec![], (0, 0)));
        k.sold(T, "14").await.unwrap();
        k.closed(REST).await;
        assert_eq!((k.moves(), k.sent()), (vec![d(G)], (0, 1)), "{:#?}", k.lines(REST));
    });
}

/// Монеты обеих на Funding: каждая продаёт своё количество, на Spot переведено ровно на двоих.
#[test]
fn two_equal_deals_take_their_own() {
    alone(async {
        let k = desk("glmr-two", BETTER).await;
        k.funding("3740.256", "0");
        k.put(glmr(T)).await;
        k.refuse(glmr(REST)).await;
        k.refuse(glmr(T)).await;
        k.closed(REST).await;
        k.closed(T).await;
        assert_eq!(k.moves().iter().sum::<rust_decimal::Decimal>(), d("3740.256"));
        assert_eq!(k.sent(), (0, 2), "{:#?} {:#?}", k.lines(REST), k.lines(T));
    });
}

/// Владелец продал монеты сам и ещё не записал, а на счёт пришли монеты другой сделки: их бот не берёт.
#[test]
fn coins_of_a_deal_on_its_way_are_not_ours() {
    alone(async {
        let k = desk("arriving", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        let mut x = other(T, LEFT, Step::Transfer);
        (x.at, x.transit_to) = (v("bsc_dex"), Some(v("bingx")));
        x.direction = Direction { asset: asset(), buy_on: v("bsc_dex"), sell_on: v("bingx"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
        k.put(x).await;
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        assert!(k.card(REST).await.contains(T));
        k.event((BalanceKind::Deposit, false), LEFT).await;
        quiet().await;
        assert_eq!((k.step(REST), k.sent(), k.moves()), (Step::WaitingHuman, (0, 0), vec![]), "{:#?}", k.lines(REST));
    });
}

/// Покупка той же монеты в полёте и чужая продажа с неизвестным исходом: ждём при любом остатке, карточка говорит, кого и почему.
#[test]
fn an_unproven_neighbour_makes_us_wait() {
    alone(async {
        for (name, why) in [("buying", "идёт покупка"), ("unsure", "исход её продажи неизвестен")] {
            let k = desk(name, BETTER).await;
            k.c.here(level(GOOD, "500000"));
            let mut x = match name {
                "buying" => other(T, "0", Step::Buying),
                _ => other(T, "1000", Step::Halted),
            };
            x.sale_unsure = name == "unsure";
            k.put(x.clone()).await;
            k.spot("100000");
            k.refuse(refused(REST)).await;
            let card = k.card(REST).await;
            assert!(card.contains(&format!("{T} — {why}")), "{card}");
            assert_eq!(k.sent(), (0, 0));
            (x.step, x.sale_unsure) = (Step::Closed, false);
            k.put(x).await;
            k.press(REST).await.unwrap();
            k.closed(REST).await;
            assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
        }
    });
}

/// Докупка на шаге «перевод».
fn top_up() -> Deal {
    let mut x = other(T, "1000", Step::Transfer);
    x.transit_to = Some(v("poloniex"));
    x
}

/// Вывод докупки ещё без хеша: её монеты могут лежать на Spot, и на нас двоих не хватает — ждём, даже если заявку биржа приняла. Хеш
/// известен — монеты ушли: она не мешает, а старые монеты владельца с Funding зря не переводятся.
#[test]
fn a_leaving_deal_counts_until_its_withdrawal_has_a_hash() {
    alone(async {
        let k = desk("leaving", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        k.put(top_up()).await;
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        assert!(k.card(REST).await.contains("у других сделок 1000"));
        assert_eq!(k.sent(), (0, 0));
        let sent = Transfer {
            venue: v("bingx"),
            asset: asset(),
            network: "BEP20".into(),
            amount: d("1000"),
            status: TransferStatus::Sent,
            venue_ref: "стенд".into(),
            tx_hash: None,
            fee: None,
            updated_at: Utc::now(),
        };
        let way = (&v("bingx"), &v("poloniex"), None);
        let _flight = stop_wait::begin(k.core(), T, way, &sent, (&asset(), &asset()), Utc::now());
        let said = k.press(REST).await.unwrap_err();
        assert!(said.contains("не хватает 1000") && said.contains("у других сделок 1000"), "{said}");
        assert_eq!(k.sent(), (0, 0), "заявка принята, но монеты ещё могли лежать на Spot");
        k.funding("5000", "0");
        // Хеш — сам по себе толчок: ни кнопки, ни события биржи дальше нет.
        stop_wait::hash(k.core(), T, "0x695");
        k.closed(REST).await;
        assert_eq!((k.moves(), k.sent()), (vec![], (0, 1)), "{:#?}", k.lines(REST));
    });
}

/// Монет хватает на всех, но что-то заморожено, а докупка ещё движется: замороженными могут быть наши — ждём. Разморожено — продаём своё.
#[test]
fn frozen_coins_and_a_moving_neighbour_mean_wait() {
    alone(async {
        let k = desk("frozen", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        k.put(top_up()).await;
        k.spot("32345.47");
        k.funding("0", "5");
        k.refuse(refused(REST)).await;
        assert!(k.card(REST).await.contains(&format!("{T} — идёт её перевод")));
        assert_eq!(k.sent(), (0, 0));
        k.funding("0", "0");
        k.event(SHIFT, "0").await;
        k.closed(REST).await;
        assert_eq!(k.sent(), (0, 1), "{:#?}", k.lines(REST));
        assert_eq!(*k.c.r.s.bingx.0.coin.lock().unwrap(), d("1000"), "монеты докупки на месте");
    });
}
