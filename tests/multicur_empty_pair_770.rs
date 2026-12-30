//! Файл: tests/multicur_empty_pair_770.rs
//! Что проверяет: решение 770, П5.1 (критик П3.3, О1, О2, М1, М2) — у монеты две пары на тех же биржах, а денег в валюте одной нет: такая пара идёт
//! после пары с деньгами (пусто; мелочь меньше минимума ордера; занято резервом возвратов; биржа отказала), хотя её спред больше; отказ
//! «денег нет» сразу ставит новый пересчёт монеты — один раз, без кадра и таймера; «ждёт пополнения» снимает и рост остатка по снимку.
//! Проверка механизма, не запись: пары к USDC и сделки СОСТАВЛЕНЫ (tests/multicur_two_common). Вторая валюта торговать начнёт в П7.5.
//! Кто вызывает: cargo test. От чего зависит: tests/{deod_661,exec_range,multicur_guard,multicur_two}_common, arb::core.

mod deod_661_common;
mod exec_range_common;
mod multicur_guard_common;
mod multicur_two_common;

use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Step;
use arb::core::executor::{self, Start};
use arb::core::signal::State;
use arb::core::types::*;
use arb::core::coin_key::CoinKey;
use arb::core::{calc_pulse, coin_ride, credit_event, evaluate_order, free_cash, ledger, limits, route_funds as rf, route_funds_hold as rfh};
use deod_661_common::{asset, d, deal, v};
use exec_range_common::alone;
use multicur_guard_common::{shim, way};
use multicur_two_common::{BASE, Two, until, usdc, ways};
use rust_decimal::Decimal;
use serde_json::json;

/// На bingx: свободно USDT и USDC.
fn money(t: &Two, usdt: &str, in_usdc: &str) {
    *t.d1.till.usdt.lock().unwrap() = d(usdt);
    *t.d1.till.usdc.lock().unwrap() = d(in_usdc);
}

/// Предпроверка прочитала остатки обеих валют.
async fn read(t: &Two) {
    for x in [way(), ways(usdc(), BASE)] {
        limits::buy_free(t.core(), &x, None).await.unwrap();
    }
}

/// Какими валютами покупают направления прохода по порядку: true — USDC.
async fn order(t: &Two) -> Vec<bool> {
    t.eval(&["bingx"]).await;
    let mut all: Vec<_> = [way(), ways(usdc(), BASE), ways(BASE, usdc()), ways(usdc(), usdc())].iter().map(|x| t.view(x)).collect();
    all.sort_by_key(|x| x.at);
    all.into_iter().map(|x| x.direction.buy_cash == usdc()).collect()
}

/// Возврат `sum` с bingx, занявший деньги.
async fn hold(t: &Two, cur: &str, sum: &str) {
    let mut x = deal("770-HOLD", "1", "1");
    (x.direction.buy_on, x.direction.sell_on, x.step) = (v("poloniex"), v("bingx"), Step::Closed);
    x.usdt_return = Some(UsdtReturn::NotReturned { result_at_failure: None, amount: d(sum), at: v("bingx"), why: "составлено".into(), maybe_sent: None, cur: Some(cur.into()), no: None });
    ledger::save(t.core(), &x).await;
}

/// Чистая часть порядка: среди пар с деньгами и среди пар без денег — прежний порядок по спреду.
#[test]
fn empty_pairs_go_last() {
    let (a, b, c) = (way(), ways(usdc(), BASE), ways(usdc(), usdc()));
    let spread = |x: &Direction| Some(if *x == c { d("3") } else if *x == b { d("2") } else { d("1") });
    let all = || vec![a.clone(), b.clone(), c.clone()];
    let got = |poor: &dyn Fn(&Direction) -> bool| evaluate_order::pairs(all(), &[], spread, poor);
    assert_eq!(got(&|_| false), [c.clone(), b.clone(), a.clone()]);
    assert_eq!(got(&|x| x.buy_cash == usdc()), [a.clone(), c.clone(), b.clone()]);
    assert_eq!(got(&|_| true), [c.clone(), b.clone(), a.clone()]);
    let none = |x: &Direction| evaluate_order::pairs(all(), &[], |_| None, |y| y == x);
    assert_eq!(none(&a), [b, c, a.clone()], "спреда нет: основная без денег — последней");
}

/// Проход ядра: пара без денег идёт после пары с деньгами, какая бы ни была причина; деньги появились — порядок снова по спреду.
#[test]
fn pass_takes_pair_with_money_first() {
    alone(async {
        let t = Two::new("poor").await;
        // У пар к USDC на poloniex спред больше; минимум ордера — 5 в валюте пары.
        t.k("0.5", "0.9").await;
        t.market("5");
        order(&t).await;
        let by_spread = order(&t).await;
        assert!(by_spread[0], "остатков ещё не читали — порядок по спреду: {by_spread:?}");
        let last = [false, false, true, true];
        for (why, sum) in [("пусто", "0"), ("меньше минимума", "4.99")] {
            money(&t, "500", sum);
            read(&t).await;
            assert_eq!(order(&t).await, last, "{why}");
        }
        money(&t, "500", "5");
        read(&t).await;
        assert_eq!(order(&t).await, by_spread, "ровно минимум — деньги есть");
        // Занято возвратом: свободно 500, из них 496 — чужой возврат USDC. Возврат USDT на ту же сумму USDC не мешает.
        money(&t, "500", "500");
        read(&t).await;
        hold(&t, "USDT", "496").await;
        assert_eq!(order(&t).await, [true, true, false, false], "занята основная валюта");
        hold(&t, "USDC", "496").await;
        assert_eq!(order(&t).await, last, "занято резервом");
        hold(&t, "USDC", "495").await;
        assert_eq!(order(&t).await, by_spread);
        // Биржа отказала «не хватает средств», хотя остаток читался большим; рост остатка возвращает паре её место.
        rfh::hold(t.core(), &ways(usdc(), BASE), 0);
        assert_eq!(order(&t).await, last, "отказ биржи");
        read(&t).await;
        assert_eq!(order(&t).await, last, "остаток тот же — денег по-прежнему нет");
        money(&t, "500", "501");
        read(&t).await;
        assert_eq!(order(&t).await, by_spread);
    });
}

/// Четыре отказа «денег нет» подряд. Возвращает: сколько пересчётов монеты поставил каждый (счётчик ядра: кадров и таймеров у стенда нет).
/// События баланса у биржи выключены.
async fn refused(name: &str, usdt: &str, in_usdc: &str, second: bool) -> Vec<u64> {
    let t = Two::new(name).await;
    t.d1.r.s.set("venue.balance_events", Some("bingx"), json!(false)).await;
    t.market("5");
    t.eval(&["bingx"]).await;
    let calc = t.calc(&way(), "9000").await;
    money(&t, usdt, in_usdc);
    let mut puts = vec![];
    for _ in 0..4 {
        if second { t.coins() } else { t.only_main() }
        let was = t.view(&way()).at;
        let before = calc_pulse::snapshot();
        let start = executor::accepted(t.core(), calc.clone()).await;
        assert!(matches!(start, Start::Started), "{name}, отказов до этого {}: {start:?}", puts.len());
        until("монета свободна", || !coin_ride::held(t.core(), &CoinKey::of(&asset()))).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let after = calc_pulse::snapshot();
        let n = after.ticks - before.ticks;
        assert_eq!(after.passes.1 - before.passes.1, n, "каждый поставленный пересчёт прошёл");
        assert_eq!(t.view(&way()).at > was, n > 0);
        puts.push(n);
    }
    assert!(free_cash::short(t.core(), &way()));
    puts
}

/// Отказ, впервые показавший «денег нет», — один новый пересчёт монеты сразу; следующие отказы не ставят ни одного: круга «отказ → пересчёт →
/// отказ» нет. Другой пары у монеты нет — не ставится ничего.
#[test]
fn empty_pair_wakes_the_other_once() {
    alone(async {
        assert_eq!(refused("push-zero", "0", "500", true).await, [1, 0, 0, 0], "пусто");
        assert_eq!(refused("push-dust", "4.99", "500", true).await, [1, 0, 0, 0], "мелочь");
        assert_eq!(refused("push-alone", "0", "500", false).await, [0; 4], "пара одна");
    });
}

/// Денег нет ни у одной пары, или вторая пара есть, но её остаток уже прочитан и пуст: пересчёт ничего бы не изменил.
#[test]
fn nobody_has_money_no_recount() {
    alone(async {
        let t = Two::new("push-none").await;
        t.eval(&["bingx"]).await;
        let calc = t.calc(&way(), "9000").await;
        money(&t, "0", "0");
        limits::buy_free(t.core(), &ways(usdc(), BASE), None).await.unwrap();
        t.coins();
        let was = t.view(&ways(usdc(), BASE)).at;
        assert!(matches!(executor::accepted(t.core(), calc).await, Start::Started));
        until("отказ прочитан", || free_cash::short(t.core(), &way())).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(t.view(&ways(usdc(), BASE)).at, was);
    });
}

/// «Ждёт пополнения» снимает рост остатка по снимку панели и по чтению перед покупкой — в своей валюте; тот же или меньший остаток — нет.
#[test]
fn growth_in_snapshot_releases_wait() {
    alone(async {
        let t = Two::new("grow").await;
        let core = t.core();
        t.d1.r.s.set("venue.balance_events", Some("bingx"), json!(true)).await;
        let (a, b) = (way(), ways(usdc(), usdc()));
        rf::clear();
        t.eval(&["bingx"]).await;
        money(&t, "50", "20");
        read(&t).await;
        for x in [&a, &b] {
            assert!(rfh::hold(core, x, shim::epoch(x)).is_some());
        }
        let waits = || (rf::waiting(&a).is_some(), rf::waiting(&b).is_some());
        let snap = async || core.venue_balances(&v("bingx"), None).await.unwrap();
        snap().await;
        assert_eq!(waits(), (true, true), "остатки прежние");
        money(&t, "50", "0");
        snap().await;
        assert_eq!(waits(), (true, true), "остаток упал");
        money(&t, "50", "1");
        snap().await;
        assert_eq!(waits(), (true, false), "выросли USDC");
        money(&t, "51", "1");
        limits::buy_free(core, &a, None).await.unwrap();
        assert_eq!(waits(), (false, false));
        // Событие поступления: пауза снята, прежний остаток забыт.
        assert!(rfh::hold(core, &b, shim::epoch(&b)).is_some());
        assert!(free_cash::short(core, &b));
        let come = BalanceChange {
            venue: v("bingx"),
            asset: Asset { chain: None, ticker: "USDC".into(), contract: None },
            delta: Decimal::ONE,
            kind: BalanceKind::Other,
            own: true,
            tx_hash: None,
            at: chrono::Utc::now(),
            source: "составлено".into(),
            account: None,
            log_index: None,
        };
        credit_event::on_change(core, come).await;
        assert!(!free_cash::short(core, &b) && rf::waiting(&b).is_none());
        rf::clear();
    });
}

/// Стенд, где пары к USDT и к USDC — кандидаты последнего прохода; сделки разрешены.
async fn candidates(name: &str) -> Two {
    let t = Two::new(name).await;
    for (k, x) in [("dry.enabled", json!(true)), ("signal.min_hold_ms", json!(0)), ("signal.min_hold_updates", json!(1)), ("signal.anomaly_spread_pct", json!("1000"))] {
        t.d1.r.s.set(k, None, x).await;
    }
    t.coins();
    t.eval(&["bingx", "poloniex"]).await;
    for x in [way(), ways(usdc(), usdc())] {
        assert_eq!(t.view(&x).state, State::Candidate, "{x:?}");
    }
    t.d1.r.s.set("dry.enabled", None, json!(false)).await;
    t
}

/// Расчёты пар идут параллельно, бедная закончила первой: монету она уступает, только если богатую сейчас считают и ей можно торговать. Иначе —
/// пробует сама: память могла устареть (критик П5.1, О1; Н1). Сама богатая не уступает никому.
#[test]
fn poor_pair_yields_only_to_a_running_calc() {
    alone(async {
        let t = candidates("yield").await;
        let (core, poor, rich) = (t.core(), way(), ways(usdc(), usdc()));
        let any = |_: &Direction| true;
        let calc = |on: bool| {
            let mut all = core.inner.queued.lock().unwrap();
            if on { all.insert(rich.clone()) } else { all.remove(&rich) };
        };
        calc(true);
        assert!(free_cash::yields(core, &poor, any).is_none(), "остатков ещё не читали");
        money(&t, "0", "500");
        read(&t).await;
        let why = free_cash::yields(core, &poor, any).expect("богатую считают");
        assert!(why.contains("пара к USDC"), "{why}");
        assert!(free_cash::yields(core, &rich, any).is_none());
        assert!(free_cash::yields(core, &poor, |x| x.buy_cash == BASE).is_none(), "богатой торговать нельзя");
        // По строке прошлого прохода богатая — кандидат, но её расчёт кончился отказом: монета — той, что готова.
        calc(false);
        assert_eq!(t.view(&rich).state, State::Candidate);
        assert!(free_cash::yields(core, &poor, any).is_none(), "богатую не считают");
        // До П7.5 вторая валюта не торгует — уступать некому, основная идёт как раньше, хотя пару к USDC считают.
        calc(true);
        t.coins();
        assert!(free_cash::yields(core, &poor, any).is_some());
        assert_eq!(executor::accepted(core, t.calc(&poor, "9000").await).await, Start::Started);
        until("монета свободна", || !coin_ride::held(core, &CoinKey::of(&asset()))).await;
    });
}

/// Биржа отказала паре, хотя деньги есть (остаток прежний), а расчёт второй пары каждый раз кончается отказом по прибыли: первая торгует. Отметку отказа
/// снимает круг сверки (Н1).
#[test]
fn wrong_memory_does_not_stop_the_pair() {
    alone(async {
        let t = candidates("wrong").await;
        t.d1.r.s.set("venue.balance_events", Some("bingx"), json!(false)).await;
        t.d1.r.s.set("ledger.reconcile_interval_s", None, json!(1)).await;
        let (core, poor, rich) = (t.core(), way(), ways(usdc(), usdc()));
        // Расчёты обеих пар к USDC кончились.
        let ended = || core.inner.queued.lock().unwrap().retain(|x| x.buy_cash != usdc());
        ended();
        money(&t, "500", "500");
        read(&t).await;
        rfh::hold(core, &poor, 0);
        assert!(free_cash::short(core, &poor));
        for frame in 0..3 {
            t.eval(&["bingx", "poloniex"]).await;
            ended();
            assert_eq!(t.view(&rich).state, State::Candidate);
            assert!(free_cash::yields(core, &poor, |_| true).is_none(), "кадр {frame}");
        }
        t.coins();
        assert_eq!(executor::accepted(core, t.calc(&poor, "9000").await).await, Start::Started);
        until("монета свободна", || !coin_ride::held(core, &CoinKey::of(&asset()))).await;
        // Остаток прочитан и до, и после отказа один и тот же: снимает отметку сам круг, а не рост остатка.
        read(&t).await;
        rfh::hold(core, &poor, 0);
        read(&t).await;
        assert!(free_cash::short(core, &poor), "чтение перед покупкой отметку не снимает");
        let task = tokio::spawn(arb::core::reconcile::run(core.clone()));
        until("отметка снята", || !free_cash::short(core, &poor)).await;
        task.abort();
    });
}

/// Панель закрыта, события прихода не было: паузу снимает круг сверки — по балансам, которые он и так прочитал (критик П5.1, М2).
#[test]
fn growth_in_reconcile_releases_wait() {
    alone(async {
        let t = Two::new("round").await;
        let core = t.core();
        t.d1.r.s.set("venue.balance_events", Some("bingx"), json!(true)).await;
        t.d1.r.s.set("ledger.reconcile_interval_s", None, json!(1)).await;
        let b = ways(usdc(), usdc());
        rf::clear();
        t.eval(&["bingx"]).await;
        money(&t, "50", "0");
        read(&t).await;
        assert!(rfh::hold(core, &b, shim::epoch(&b)).is_some());
        money(&t, "50", "7");
        let task = tokio::spawn(arb::core::reconcile::run(core.clone()));
        until("пауза снята", || rf::waiting(&b).is_none()).await;
        task.abort();
        assert!(!free_cash::short(core, &b));
        rf::clear();
    });
}

/// Списка валют у биржи нет — памяти денег нет: ни порядок, ни пауза, ни пересчёт от остатка не зависят.
#[test]
fn single_currency_has_no_memory() {
    alone(async {
        let desk = multicur_guard_common::desk("770-nomem").await;
        let core = &desk.r.s.core;
        *desk.till.usdt.lock().unwrap() = d("0");
        assert_eq!(limits::buy_free(core, &way(), None).await.unwrap().0, d("0"));
        rfh::hold(core, &way(), 0);
        assert!(!free_cash::short(core, &way()) && free_cash::reads(core, &way()) == 0);
        assert!(rfh::on_zero(core, &way(), (shim::epoch(&way()), 0)).is_none());
        rf::clear();
    });
}
