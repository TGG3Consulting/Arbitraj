//! Файл: tests/withdraw_recheck_flow_695.rs
//! Что делает: проверка механизма, не запись — решение 695 от отказа вывода до продажи на живом ядре: монеты заморожены, пришли на Spot, лежат
//! на Funding; «ещё выгодно» и «где выгодно»; второй отказ. Числа AVAX — по хронологии владельца.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/recheck_695_common.
mod deod_661_common;
mod exec_range_common;
mod recheck_695_common;
mod withdraw_closed_common;

use arb::core::deal::Step;
use arb::gateway::errors::ErrorCode;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use exec_range_common::*;
use recheck_695_common::*;
use serde_json::json;
use withdraw_closed_common::GOOD;
use withdraw_closed_common::door::Out;

/// AVAX (по хронологии владельца): отказ, монеты заморожены на Funding — карточка с числами и ни одного ордера; пришли на Spot — бот сам
/// продолжает: здесь в плюс, одна продажа, карточки больше нет.
#[test]
fn frozen_coins_wait_and_the_deal_goes_on_by_itself() {
    alone(async {
        let k = desk("avax", BETTER).await;
        k.funding("0", "346.7529");
        let mut x = refused(REST);
        (x.qty, x.invested, x.spent) = (d("346.7529"), d("2"), d("0"));
        k.refuse(x).await;
        let card = k.card(REST).await;
        let numbers = "Нужно 346.7529 DEOD, не хватает 346.7529. Spot 0; Funding 0, заморожено 346.7529; у других сделок 0";
        assert!(card.contains(numbers), "{card}");
        assert_eq!(arb::notify::reason::short(&card), card, "на экране — целиком");
        assert!(!card.contains("составлено"), "ответ биржи — не в карточке: {card}");
        assert_eq!((k.step(REST), k.sent(), k.moves()), (Step::WaitingHuman, (0, 0), vec![]));
        k.funding("0", "0");
        k.spot("346.7529");
        k.event(SHIFT, "0").await;
        k.closed(REST).await;
        assert_eq!((k.sent(), k.moves()), ((0, 1), vec![]), "{:#?}", k.lines(REST));
        assert!(k.alert(REST).is_none());
    });
}

/// Монеты на Funding: один перевод ровно недостающего, повторное чтение, продажа. Карточка человеку не понадобилась.
#[test]
fn coins_on_funding_are_moved_once() {
    alone(async {
        let k = desk("funding", BETTER).await;
        k.c.here(level(GOOD, "500000"));
        k.funding(LEFT, "0");
        k.refuse(refused(REST)).await;
        k.closed(REST).await;
        assert_eq!((k.moves(), k.sent()), (vec![d(LEFT)], (0, 1)), "{:#?}", k.lines(REST));
        assert!(k.reads() >= 2, "после перевода счета читаются снова");
        assert!(k.alert(REST).is_none());
    });
}

/// Здесь минус, исходная площадка лучше: второй вывод туда и продажа там. Перегоном первый вывод сделки не считается.
#[test]
fn a_loss_here_resumes_the_original_direction() {
    alone(async {
        let k = desk("origin", BETTER).await;
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        k.closed(REST).await;
        let x = k.deal(REST);
        assert_eq!((k.sent(), x.at, x.relays), ((1, 0), v("poloniex"), 0), "{:#?}", k.lines(REST));
        assert_eq!(k.c.moved(), vec![d(LEFT)], "выведено ровно количество сделки");
    });
}

/// Исходная площадка хуже, третья лучше: монеты едут на третью.
#[test]
fn a_better_third_venue_gets_the_coins() {
    alone(async {
        let k = desk("third", "0.0060").await;
        let s = &k.c.r.s;
        s.set("venue.status_poll_ms", Some("bsc_dex"), json!(10)).await;
        s.set("transfer.max_time_s", Some("bsc_dex"), json!(60)).await;
        s.sigma("bsc_dex").await;
        *s.dex.0.bids.lock().unwrap() = level(BETTER, "1000000");
        k.c.r.settled().await;
        s.coins(true, &["bingx", "poloniex", "bsc_dex"]);
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        k.closed(REST).await;
        assert_eq!((k.sent(), k.deal(REST).at), ((1, 0), v("bsc_dex")), "{:#?}", k.lines(REST));
    });
}

/// Второй отказ, на Spot осталась пыль, монеты заморожены (случай CAT): пыль не продаётся, карточка говорит, что дальше — продажа здесь;
/// монеты вернулись — перевод и продажа здесь, третьего вывода нет.
#[test]
fn a_second_refusal_never_sells_dust_and_never_withdraws_again() {
    alone(async {
        for code in [ErrorCode::WithdrawLocked, ErrorCode::WithdrawRejected] {
            let k = desk(&format!("second-{code:?}"), BETTER).await;
            k.spot(LEFT);
            k.c.lock.plan(&[Out::Refuse(code)]);
            let (shop, shelf) = (k.c.r.s.bingx.clone(), k.shelf.clone());
            *k.shelf.on_refusal.lock().unwrap() = Some(Box::new(move || {
                *shop.0.coin.lock().unwrap() = d("0.5");
                *shelf.funding_locked.lock().unwrap() = d(LEFT) - d("0.5");
            }));
            k.refuse(refused(REST)).await;
            until("второй вывод отклонён", || k.sent().0 == 1).await;
            let card = k.card(REST).await;
            assert!(card.contains("Дальше — продажа здесь"), "{card}");
            assert_eq!(k.sent(), (1, 0), "{:#?}", k.lines(REST));
            *k.shelf.funding_locked.lock().unwrap() = d("0");
            *k.shelf.funding.lock().unwrap() = d(LEFT) - d("0.5");
            k.event(SHIFT, "0").await;
            k.closed(REST).await;
            assert_eq!((k.sent(), k.moves()), ((1, 1), vec![d(LEFT) - d("0.5")]), "{:#?}", k.lines(REST));
            assert_eq!(k.deal(REST).at, v("bingx"));
        }
    });
}

/// Второй вывод отклонён по частоте запросов: метки «вывод отклонён» этот код сам не ставит. Продажа здесь прошла частью — остаток третьего
/// вывода не просит, хотя там дороже.
#[test]
fn a_rate_limited_second_withdrawal_is_the_last_one() {
    alone(async {
        let k = desk("limited", BETTER).await;
        k.spot(LEFT);
        k.c.lock.plan(&[Out::Limit(None)]);
        k.c.r.s.replies(&[Reply::Upto("10000")]);
        k.refuse(refused(REST)).await;
        k.closed(REST).await;
        let t = k.lines(REST);
        assert_eq!((k.sent().0, k.deal(REST).at), (1, v("bingx")), "{t:#?}");
        assert!(k.sent().1 > 1, "продано не одной частью: {t:#?}");
        assert_eq!(count(&t, "ещё одного не будет (решение 695)"), 1, "{t:#?}");
    });
}

/// Режим застрявшей монеты — не «Перегон»: вывода нет, продажа здесь по порогу.
#[test]
fn without_the_relay_mode_the_deal_is_sold_here() {
    alone(async {
        let k = desk("mode", BETTER).await;
        k.c.r.s.set("stuck.mode", None, json!("loss_limit")).await;
        k.c.r.settled().await;
        k.spot(LEFT);
        k.refuse(refused(REST)).await;
        k.closed(REST).await;
        assert_eq!((k.sent(), k.deal(REST).at), ((0, 1), v("bingx")), "{:#?}", k.lines(REST));
    });
}
