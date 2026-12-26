//! Файл: tests/withdraw_closed_relay_685.rs
//! Что делает: проверка механизма, не запись — решение 685 на живом ядре: вывод с биржи закрыт до срока, на другой площадке дороже.
//! Закрыт заранее или отказан со сроком — одно ожидание и один вывод после срока; второй отказ, отказ без срока, малая разница, нет
//! разрешения на перегон — прежняя продажа здесь; первый вывод сделки перегоном не считается.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, relay, withdraw_closed), tests/withdraw_closed_common.
mod deod_661_common;
mod exec_range_common;
mod withdraw_closed_common;

use std::time::Duration;

use arb::core::deal::Step;
use arb::core::op_error::OpError;
use arb::core::sell_loop::hop;
use arb::core::vol::Volatility;
use arb::core::withdraw_closed::{again, rechoose};
use arb::gateway::errors::{ErrorCode, GatewayError};
use deod_661_common::*;
use exec_range_common::*;
use serde_json::json;
use withdraw_closed_common::door::Out;
use withdraw_closed_common::*;

/// Вывод закрыл кто-то другой ещё до сделки: до срока ни одного запроса, после — один вывод; здесь ордеров нет.
#[test]
fn a_closed_withdrawal_is_waited_out() {
    alone(async {
        let c = case("ahead", BETTER, 1).await;
        let end = c.lock.shut(SHUT);
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), count(&t, WAITS), count(&t, AGAIN)), ((Step::Closed, 1, 0), 1, 0), "{t:#?}");
        assert!(c.first_asked() >= end, "запрос раньше срока");
        assert_eq!((c.moved(), c.r.there(), c.deal().relays), (vec![d(LEFT)], vec![landed()], 1), "{t:#?}");
    });
}

/// Отказ пришёл со сроком: выход выбран заново, одно ожидание, второй запрос принят. Настоящий перегон считается.
#[test]
fn a_refusal_with_a_term_is_waited_out_once() {
    alone(async {
        let c = case("refused", BETTER, 1).await;
        c.lock.plan(&[Out::Limit(Some(SHUT))]);
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), count(&t, AGAIN), count(&t, WAITS)), ((Step::Closed, 2, 0), 1, 1), "{t:#?}");
        assert_eq!((c.r.there(), c.deal().relays), (vec![landed()], 1), "{t:#?}");
    });
}

/// После ожидания вывод снова отказан: продажа здесь по порогу, второго ожидания и третьего запроса нет.
#[test]
fn the_second_refusal_sells_here() {
    alone(async {
        let c = case("twice", BETTER, 1).await;
        c.lock.plan(&[Out::Limit(Some(SHUT)), Out::Limit(Some(LONG))]);
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), count(&t, AGAIN), count(&t, WAITS)), ((Step::Closed, 2, 1), 1, 1), "{t:#?}");
        assert!(c.r.there().is_empty(), "{t:#?}");
    });
}

/// Срока в ответе нет: ни ожидания, ни повторного выбора — прежняя продажа здесь.
#[test]
fn a_refusal_without_a_term_goes_the_old_way() {
    alone(async {
        let c = case("no-term", BETTER, 1).await;
        c.lock.plan(&[Out::Limit(None)]);
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), count(&t, AGAIN), count(&t, WAITS)), ((Step::Closed, 1, 1), 0, 0), "{t:#?}");
        assert_eq!(count(&t, "вывод не повторяем"), 1, "{t:#?}");
    });
}

/// На цели лучше, но меньше обычного хода цены за час — продажа здесь сразу. При том же стакане и коротком сроке — ждём.
#[test]
fn a_small_gain_is_not_worth_an_hour() {
    alone(async {
        for (name, long, waits) in [("hour", Duration::from_secs(3600), false), ("moment", SHUT, true)] {
            let c = case(name, "0.0083", 1).await;
            c.lock.shut(long);
            let t = c.r.sell(loss()).await;
            assert_eq!((count(&t, WAITS), c.r.s.orders().is_empty()), (usize::from(waits), waits), "{t:#?}");
            assert_eq!(t.iter().any(|l| l.contains("обычный ход цены за это время")), !waits, "{t:#?}");
        }
    });
}

/// Ждать не из чего: перегоны исчерпаны, режим другой, σ цели не измерена, целей нет — прежний путь, продажа здесь.
#[test]
fn without_a_relay_nothing_waits() {
    alone(async {
        for name in ["relays", "mode", "sigma", "targets"] {
            let c = case(name, BETTER, 1).await;
            match name {
                "mode" => {
                    c.r.s.set("stuck.max_loss_pct", None, json!("20")).await;
                    c.r.s.set("stuck.mode", None, json!("loss_limit")).await;
                    c.r.settled().await;
                }
                "sigma" => *c.r.s.core.inner.vol.lock().unwrap() = Volatility::default(),
                "targets" => c.r.s.coins(true, &["bingx"]),
                _ => {}
            }
            c.lock.shut(LONG);
            let mut x = loss();
            x.relays = u64::from(name == "relays");
            let t = c.r.sell(x).await;
            assert_eq!((c.end(), count(&t, WAITS)), ((Step::Closed, 0, 1), 0), "{name}: {t:#?}");
        }
    });
}

/// Цены здесь нет, цель оценена: продать нечем — ждём срок и везём.
#[test]
fn an_unknown_price_here_waits() {
    alone(async {
        let c = case("no-price", BETTER, 1).await;
        c.here(vec![]);
        c.lock.shut(SHUT);
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), count(&t, WAITS)), ((Step::Closed, 1, 0), 1), "{t:#?}");
        // Тиков за это время — десятки, строка о цене — одна на ожидание (вторую может дать сам «Перегон»).
        let quiet = c.r.journal().await.iter().filter(|x| x.0 == "core.stuck" && x.1.contains("котировк")).count();
        assert!((1..=4).contains(&quiet), "{quiet}");
    });
}

/// Глубины здесь — на часть, на цели — ещё меньше: сравнение на одном количестве, как у выбора цели (528). «Здесь» на своей, большей
/// части дало бы минус и продажу вместо ожидания.
#[test]
fn the_comparison_is_on_one_quantity() {
    alone(async {
        let c = case("part", BETTER, 1).await;
        // Часть приносит меньше вложенного на всё: порог убытка — не предмет теста.
        c.r.s.set("stuck.relay_max_loss_pct", None, json!("90")).await;
        c.r.settled().await;
        c.here(level(HERE, "15000"));
        *c.r.s.polo.0.bids.lock().unwrap() = level(BETTER, "10000");
        c.lock.shut(SHUT);
        let t = c.r.sell(loss()).await;
        assert_eq!(count(&t, WAITS), 1, "{t:#?}");
    });
}

/// Первый вывод сделки, доехавший после ожидания, — не перегон: и закрытый заранее, и отказанный (так его передаёт executor.rs).
#[test]
fn the_first_leg_is_not_a_relay() {
    alone(async {
        for refused in [false, true] {
            let c = case(&format!("leg-{refused}"), BETTER, 1).await;
            c.lock.shut(SHUT);
            let mut x = first_leg();
            let core = c.r.s.core.clone();
            if refused {
                (x.step, x.transit_to) = (Step::Transfer, Some(v("poloniex")));
                arb::core::ledger::save(&core, &x).await;
                let e = GatewayError::new(ErrorCode::RateLimited, Some(v("bingx")), "составлено по контракту: слишком часто");
                let e = OpError::from(&e);
                assert!(again(&core, &x, (&v("bingx"), &v("poloniex")), &e));
                hop(rechoose(&core, x, &v("poloniex"), &e, true)).await;
            } else {
                c.r.sell(x).await;
            }
            let t = c.r.s.lines(REST);
            assert_eq!((c.end(), count(&t, WAITS), count(&t, AGAIN)), ((Step::Closed, 1, 0), 1, usize::from(refused)), "{t:#?}");
            assert_eq!((c.r.there(), c.deal().relays), (vec![landed()], 0), "{t:#?}");
        }
    });
}

/// Повторный выбор — только для отказа по частоте с известным сроком и один на сделку.
#[test]
fn the_second_choice_has_strict_conditions() {
    alone(async {
        let c = case("strict", BETTER, 1).await;
        let core = &c.r.s.core;
        let mut x = first_leg();
        (x.step, x.transit_to) = (Step::Transfer, Some(v("poloniex")));
        arb::core::ledger::save(core, &x).await;
        let (from, to) = (v("bingx"), v("poloniex"));
        let e = |code| OpError::from(&GatewayError::new(code, Some(v("bingx")), "тест"));
        let ask = |x: &arb::core::deal::Deal, code| again(core, x, (&from, &to), &e(code));
        assert!(!ask(&x, ErrorCode::RateLimited), "срок не известен");
        c.lock.shut(LONG);
        assert!(ask(&x, ErrorCode::RateLimited));
        for code in [ErrorCode::OutcomeUnknown, ErrorCode::WithdrawRejected, ErrorCode::WithdrawLocked, ErrorCode::Unreachable] {
            assert!(!ask(&x, code), "{code:?}");
        }
        assert!(!again(core, &x, (&from, &from), &e(ErrorCode::RateLimited)), "едем не туда");
        let mut other = x.clone();
        other.withdraw_closed = Some(Default::default());
        assert!(!ask(&other, ErrorCode::RateLimited), "уже выбирали");
        x.qty -= d("1");
        assert!(!ask(&x, ErrorCode::RateLimited), "сделка в учёте другая");
    });
}
