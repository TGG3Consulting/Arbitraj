//! Файл: tests/core_exec_range_edges.rs
//! Что делает: проверка механизма, составлено по документации — решение 683, стыки (стенд tests/exec_range_common): рыночный
//! ордер под то же правило, отказ вывода, срыв до вывода (681), новый сосед (682), запрет, появившийся после сверки, цель-DEX,
//! обратный перегон на биржу, которая продажу не даёт.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, sell_unsent, relay, return_again), tests/exec_range_common.
mod deod_661_common;
mod exec_range_common;
mod return_depth_682_common;

use arb::core::deal::Step;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use exec_range_common::way::Cut;
use exec_range_common::*;
use return_depth_682_common::{drop_deal, put, rider};

/// Сколько рыночных ордеров было здесь.
fn markets(r: &Range) -> usize {
    r.s.orders().iter().filter(|o| o.0).count()
}

/// Лимитный отклонён по цене, рыночный снят диапазоном — пометка есть и у него: повторы, сравнение, перегон. Рыночный один.
#[test]
fn a_market_order_cut_by_the_range_counts_too() {
    alone(async {
        let r = range("market", BETTER, "poloniex", 1).await;
        r.s.replies(&[Reply::Refuse("price")]);
        let t = r.sell(gain()).await;
        assert_eq!((markets(&r), r.s.orders().len(), r.sent()), (1, TRIES + 1, vec!["bingx"]), "{t:#?}");
        assert_eq!((count(&t, COMPARED), r.s.saved(REST).step), (1, Step::Closed), "{t:#?}");
    });
}

/// Рыночный снят диапазоном на последней попытке: сравнение идёт по его ошибке, второго рыночного нет.
#[test]
fn the_last_try_may_be_the_market_order() {
    alone(async {
        let r = range("market-last", BETTER, "poloniex", 1).await;
        let shop = r.s.bingx.clone();
        r.way.on("order bingx", Box::new(|| {}));
        r.way.on("order bingx", Box::new(move || shop.0.replies.lock().unwrap().push_back(Reply::Refuse("price"))));
        let t = r.sell(gain()).await;
        assert_eq!((markets(&r), r.s.orders().len(), r.sent()), (1, TRIES + 1, vec!["bingx"]), "{t:#?}");
        assert!(r.s.orders()[TRIES].0, "последний — рыночный: {t:#?}");
    });
}

/// После сравнения продажа здесь идёт по порогу, а не по правилу «итог не ниже нуля»: отказ цены при убытке в пределах порога
/// ведёт к рыночному ордеру (раньше предел был ноль). Дальше — человек.
#[test]
fn the_last_sale_here_follows_the_loss_limit() {
    alone(async {
        let r = range("limit", "0.0078", "poloniex", 1).await;
        let shop = r.s.bingx.clone();
        r.after_tries(move || {
            shop.0.replies.lock().unwrap().push_back(Reply::Refuse("price"));
            shop.0.after_order.lock().unwrap().push_back(level("0.0065", "500000"));
        });
        let t = r.sell(gain()).await;
        assert_eq!((markets(&r), r.s.orders().len(), r.sent()), (1, TRIES + 2, vec![]), "{t:#?}");
        assert!(count(&t, "stuck.relay_max_loss_pct") > 0, "{t:#?}");
        assert_eq!(r.s.saved(REST).step, Step::WaitingHuman, "{t:#?}");
    });
}

/// Вывод отклонён: одна продажа здесь, человек; второго вывода и второго сравнения нет.
#[test]
fn a_refused_withdrawal_ends_here() {
    alone(async {
        let r = range("no-out", BETTER, "poloniex", 2).await;
        *r.way.refuse.lock().unwrap() = true;
        let t = r.sell(gain()).await;
        assert_eq!((r.sent(), r.s.orders().len(), r.there()), (vec!["bingx"], TRIES + 1, vec![]), "{t:#?}");
        assert_eq!((count(&t, COMPARED), r.s.saved(REST).step), (1, Step::WaitingHuman), "{t:#?}");
    });
}

/// Срыв до запроса вывода: выход выбран заново один раз. Адрес появился — вывод один; не появился — вывода нет, человек.
#[test]
fn a_trip_that_never_started_is_chosen_again_once() {
    alone(async {
        for (misses, sent, end) in [(1, vec!["bingx"], Step::Closed), (9, vec![], Step::WaitingHuman)] {
            let r = range(&format!("681-{misses}"), BETTER, "poloniex", 1).await;
            *r.way.no_address.lock().unwrap() = misses;
            let t = r.sell(gain()).await;
            assert_eq!(count(&t, "Один раз выбираем выход заново"), 1, "{t:#?}");
            // Повторный выбор — снова со сравнением: с «здесь выгодно» он продал бы здесь, не доехав до второго перегона.
            assert_eq!(t.iter().filter(|l| l.starts_with("Перегон на") && l.contains("ожидается")).count(), 2, "{t:#?}");
            assert_eq!((r.sent(), r.s.saved(REST).step), (sent, end), "{t:#?}");
            assert_eq!(r.s.orders().len(), TRIES + usize::from(misses > 1), "{t:#?}");
        }
    });
}

/// Пока считали цель, туда поехала другая наша сделка: один пересчёт, и он тоже не продаёт здесь только потому, что выгодно.
#[test]
fn a_new_neighbour_keeps_the_comparison() {
    alone(async {
        let r = range("682", BETTER, "poloniex", 1).await;
        let core = r.s.core.clone();
        r.way.on("quote poloniex", Box::new(move || put(&core, rider("682-N", "bsc_dex", "poloniex", "100"))));
        // Сосед уехал до самого вывода: доля на счёте цели — не предмет теста.
        let core = r.s.core.clone();
        r.way.on("address poloniex", Box::new(move || drop_deal(&core, "682-N")));
        let t = r.sell(gain()).await;
        assert_eq!((count(&t, "считаем ещё раз"), count(&t, COMPARED)), (1, 1), "{t:#?}");
        assert_eq!((r.s.orders().len(), r.sent(), r.s.saved(REST).step), (TRIES, vec!["bingx"], Step::Closed), "{t:#?}");
    });
}

/// Цель ушла на паузу во время сверки остатка: строка об этом в хронологии и прежняя продажа здесь.
#[test]
fn a_ban_after_the_balance_check_sells_here() {
    alone(async {
        let r = range("ban", BETTER, "poloniex", 1).await;
        let (core, way) = (r.s.core.clone(), r.way.clone());
        r.after_tries(move || {
            let pause = move || {
                core.inner.risk.lock().unwrap().venue_paused.insert(v("poloniex"), "тест".into());
            };
            way.on("balance bingx", Box::new(pause));
        });
        let t = r.sell(gain()).await;
        assert_eq!((count(&t, COMPARED), count(&t, "сравнить площадки нельзя")), (1, 1), "{t:#?}");
        assert_eq!((r.s.orders().len(), r.sent(), r.s.saved(REST).step), (TRIES + 1, vec![], Step::WaitingHuman), "{t:#?}");
    });
}

/// Цель — DEX, первая же продажа там откатилась в блоке: повторы уже потрачены — человек, второй отправки нет.
#[test]
fn a_reverted_sale_on_a_dex_target_goes_to_the_human() {
    alone(async {
        let r = range("dex", BETTER, "bsc_dex", 1).await;
        r.way.cuts.lock().unwrap().insert("bsc_dex", Cut::Reverted);
        let t = r.sell(gain()).await;
        assert_eq!((r.sent(), r.there()), (vec!["bingx"], vec![landed()]), "{t:#?}");
        let x = r.s.saved(REST);
        assert_eq!((x.step, x.at, x.qty), (Step::WaitingHuman, v("bsc_dex"), landed()), "{t:#?}");
    });
}

/// Техдолг решения 683: на цели цена упала, и «Перегон» везёт монету обратно на биржу, которая продажу не даёт. Круг
/// конечен: перегонов не больше stuck.max_relays, конец — человек.
#[test]
fn a_return_to_the_same_venue_is_finite() {
    alone(async {
        for (relays, sent) in [(1, vec!["bingx"]), (2, vec!["bingx", "poloniex"]), (5, vec!["bingx", "poloniex"])] {
            let r = range(&format!("back-{relays}"), BETTER, "poloniex", relays).await;
            *r.way.after.lock().unwrap() = Some((r.s.polo.clone(), level("0.0040", "1000000")));
            let t = r.sell(gain()).await;
            assert_eq!((r.sent(), count(&t, COMPARED)), (sent.clone(), 1), "{t:#?}");
            let x = r.s.saved(REST);
            assert_eq!((x.step, x.relays as usize), (Step::WaitingHuman, sent.len()), "{t:#?}");
            // На бирже-источнике после возврата — один ордер, повторов нет.
            assert_eq!((r.s.orders().len(), r.there().len()), (TRIES + sent.len() - 1, 0), "{t:#?}");
        }
    });
}
