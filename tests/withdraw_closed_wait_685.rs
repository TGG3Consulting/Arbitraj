//! Файл: tests/withdraw_closed_wait_685.rs
//! Что делает: проверка механизма, не запись — решение 685, что происходит ВО ВРЕМЯ ожидания: здесь стало выгодно; ордер не исполнился
//! или исполнился частично; хвост отрезан; запись учёта изменилась; человек решил сам; вывод отклонён после ожидания; перезапуск.
//! Кто вызывает: cargo test. От чего зависит: arb::core (relay, withdraw_closed*, closed_take, withdraw_block), tests/withdraw_closed_common.
mod deod_661_common;
mod exec_range_common;
mod withdraw_closed_common;

use arb::core::closed_take;
use arb::core::deal::{Deal, Step};
use arb::core::types::{Direction, PriceLevel};
use arb::core::withdraw_block;
use arb::core::withdraw_closed::Mark;
use arb::gateway::errors::ErrorCode;
use chrono::{TimeDelta, Utc};
use deod_661_common::shop::{Bids, Reply};
use deod_661_common::*;
use exec_range_common::*;
use withdraw_closed_common::door::Out;
use withdraw_closed_common::*;

/// Хороший верх на 25 000 монет и мусор под ним: всё вместе — в плюс.
fn junk_tail() -> Bids {
    let l = |p: &str, q: &str| PriceLevel { price: d(p), qty: d(q) };
    vec![l("0.0120", "25000"), l("0.0020", "500000")]
}

/// Время, до которого ждём, в каждой строке об ожидании.
fn ends(t: &[String]) -> Vec<String> {
    let tail = |l: &String| l.split(WAITS).nth(1).map(|x| x.trim().chars().take(8).collect());
    t.iter().filter_map(tail).collect()
}

fn alerts(c: &Case) -> usize {
    c.r.s.core.inner.alerts.lock().unwrap().len()
}

/// Цена здесь поднялась — продано сразу, вывода не было.
#[test]
fn a_good_price_here_sells_at_once() {
    alone(async {
        let c = case("good", BETTER, 1).await;
        c.lock.shut(LONG);
        let shop = c.r.s.bingx.clone();
        c.once_waiting(move || *shop.0.bids.lock().unwrap() = level(GOOD, "500000"));
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), count(&t, WAITS)), ((Step::Closed, 0, 1), 1), "{t:#?}");
    });
}

/// Остаток: сделка в плюсе за счёт проданной части, но сам он здесь ниже своей себестоимости — не продан, уехал после срока.
#[test]
fn a_rest_below_its_cost_is_not_sold() {
    alone(async {
        let c = case("rest", BETTER, 1).await;
        c.lock.shut(SHUT);
        let t = c.r.sell(tail()).await;
        assert_eq!((c.end(), count(&t, WAITS)), ((Step::Closed, 1, 0), 1), "{t:#?}");
    });
}

/// Ордер во время ожидания снят пустым или исполнен частично, цена вернулась в минус: ждём до ТОГО ЖЕ срока, в минус не продаём.
#[test]
fn a_failed_sale_keeps_the_same_term() {
    alone(async {
        for (reply, left) in [(Reply::Empty, d(LEFT)), (Reply::Upto("10000"), d(LEFT) - d("10000"))] {
            let c = case(&format!("retry-{left}"), BETTER, 1).await;
            c.lock.shut(SHUT);
            let shop = c.r.s.bingx.clone();
            c.once_waiting(move || {
                shop.0.replies.lock().unwrap().push_back(reply);
                shop.0.after_order.lock().unwrap().push_back(level(HERE, "500000"));
                *shop.0.bids.lock().unwrap() = level(GOOD, "500000");
            });
            let t = c.r.sell(loss()).await;
            assert_eq!((c.end(), c.moved()), ((Step::Closed, 1, 1), vec![left]), "{reply:?}: {t:#?}");
            let ends = ends(&t);
            assert!(ends.len() == 2 && ends[0] == ends[1], "{ends:?}");
        }
    });
}

/// Мусорный хвост во время ожидания отрезан: продан только хороший верх, хвост уехал после срока. Ожидание отбыто, а вывод снова
/// закрыт — везти некуда: уходит всё одним ордером, как раньше.
#[test]
fn a_junk_tail_is_kept_while_it_can_travel() {
    alone(async {
        let c = case("tail", BETTER, 1).await;
        c.lock.shut(SHUT);
        let shop = c.r.s.bingx.clone();
        c.once_waiting(move || *shop.0.bids.lock().unwrap() = junk_tail());
        let t = c.r.sell(loss()).await;
        assert_eq!(c.r.s.orders().iter().map(|o| o.1).collect::<Vec<_>>(), vec![d("25000")], "{t:#?}");
        assert_eq!((c.moved(), c.deal().step), (vec![d(LEFT) - d("25000")], Step::Closed), "{t:#?}");

        let c = case("tail-spent", BETTER, 1).await;
        c.lock.shut(LONG);
        c.here(junk_tail());
        let mut x = loss();
        x.withdraw_closed = Some(Box::new(Mark { again: false, until: Some(Utc::now() - TimeDelta::seconds(1)) }));
        let t = c.r.sell(x).await;
        assert_eq!(c.r.s.orders()[0].1, d(LEFT), "{t:#?}");
        assert_eq!((c.lock.asked.lock().unwrap().len(), count(&t, WAITS)), (0, 0), "{t:#?}");
    });
}

/// Ожидание отбыто — отметка пережила запись в базу и загрузку: второго нет, продажа здесь по порогу.
#[test]
fn a_spent_term_never_waits_again() {
    alone(async {
        let c = case("spent", BETTER, 1).await;
        c.lock.shut(LONG);
        let mut x = loss();
        assert!(!serde_json::to_string(&x).unwrap().contains("withdraw_closed"), "без ожидания запись прежняя");
        x.withdraw_closed = Some(Box::new(Mark { again: true, until: Some(Utc::now() - TimeDelta::seconds(1)) }));
        let x: Deal = serde_json::from_str(&serde_json::to_string(&x).unwrap()).unwrap();
        let t = c.r.sell(x).await;
        assert_eq!((c.end(), count(&t, WAITS)), ((Step::Closed, 0, 1), 0), "{t:#?}");
        assert!(count(&t, "срок ожидания вышел") > 0, "{t:#?}");
    });
}

/// Пока ждали, в учёте изменились количество и затраты: ожидание продолжается с новой записью, чужая правка цела.
#[test]
fn a_changed_record_is_taken_from_the_ledger() {
    alone(async {
        let c = case("changed", BETTER, 1).await;
        c.lock.shut(SHUT);
        let (core, shop) = (c.r.s.core.clone(), c.r.s.bingx.clone());
        c.once_waiting(move || {
            *shop.0.coin.lock().unwrap() = d("30000");
            let mut deals = core.inner.deals.lock().unwrap();
            let x = deals.get_mut(REST).unwrap();
            (x.qty, x.spent) = (d("30000"), d("19.5"));
        });
        let t = c.r.sell(loss()).await;
        assert_eq!((c.end(), c.moved()), ((Step::Closed, 1, 0), vec![d("30000")]), "{t:#?}");
        assert!(c.deal().spent >= d("19.5"), "{t:#?}");
        let log = c.r.journal().await;
        assert_eq!(log.iter().filter(|x| x.1.contains("количество изменилось")).count(), 1, "{log:#?}");
    });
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
        assert!(closed_take::take(&core, REST, "тест").is_err());
        let id = core.inner.alerts.lock().unwrap().keys().next().unwrap().clone();
        arb::core::manual::sell_now(&core, &id, false).await.unwrap();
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

/// Монета газа сети (как BNB): её остаток «Перегон» сам не сверяет. После ожидания везём не больше, чем на счёте.
#[test]
fn a_gas_coin_never_takes_foreign_coins() {
    alone(async {
        let c = case("native", BETTER, 1).await;
        c.r.s.set("dex.native_ticker", Some("bsc_dex"), serde_json::json!(COIN)).await;
        c.r.s.set("dex.native_wrapped", Some("bsc_dex"), serde_json::json!(format!("{:#x}", asset().contract.unwrap()))).await;
        c.r.settled().await;
        assert!(arb::core::native::is_native(&c.r.s.core, &asset()));
        c.lock.shut(SHUT);
        let shop = c.r.s.bingx.clone();
        c.once_waiting(move || *shop.0.coin.lock().unwrap() = d("30000"));
        let t = c.r.sell(loss()).await;
        assert_eq!((count(&t, WAITS), c.moved()), (1, vec![d("30000")]), "{t:#?}");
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
        assert_eq!(count(&t, "ждала открытия вывода, вывод не отправлялся"), 1, "{t:#?}");
    });
}

/// Часть 2: пока вывод закрыт, покупок на этой бирже нет, продажа на ней не задета; отказ — один и тот же текст; срок вышел — можно.
#[test]
fn no_purchase_where_the_withdrawal_is_closed() {
    alone(async {
        let c = case("entry", BETTER, 1).await;
        let core = &c.r.s.core;
        let dir = |a: &str, b: &str| Direction { asset: asset(), buy_on: v(a), sell_on: v(b) };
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
