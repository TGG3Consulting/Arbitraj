//! Файл: tests/credit_decide_order_660.rs
//! Что делает: решение 660 — ПРОВЕРКА МЕХАНИЗМА (суммы заданы тестом) на стенде с читаемым балансом
//! (tests/live_660_common). K13 — две сделки по 100, на счёте видно 100: при любом порядке и поведении (Stuck, Button,
//! Wait через fact_wait.rs) сумма долей не больше 100; K7 — отмена во время ожидания ничего не записывает; ответ
//! владельца В1 — прежний остаток счёта сделкам с остатком не достаётся.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/live_660_common, tests/t198_common, tests/t198_live.

mod live_660_common;
mod t198_common;
mod t198_live;

use std::time::Duration;

use arb::core::Core;
use arb::core::credit_alert::Unread;
use arb::core::credit_fact::{Basis, confirm, rest, set_rest};
use arb::core::deal::{Deal, Step};
use arb::core::remain_fact::reconcile_as;
use live_660_common::{live, mem};
use rust_decimal::Decimal;
use t198_common::{credited, d};
use t198_live::big;

/// Сделка BTC на `v`, ждёт доли: запись `r`, посторонних `u`, зачислена на `sec`-й секунде.
fn deal(id: &str, v: &str, r: &str, u: &str, sec: i64) -> Deal {
    let mut a = credited(id, v, d(r));
    a.direction.asset.ticker = "BTC".into();
    let c = a.credit.as_deref_mut().unwrap();
    c.at = chrono::DateTime::from_timestamp(1_800_000_000 + sec, 0).unwrap();
    (c.outsider, c.outsider_at) = (Some(d(u)), Some(c.at));
    a
}

async fn save(core: &Core, list: &[&Deal]) {
    for x in list {
        arb::core::ledger::save(core, x).await;
    }
}

/// Подтверждённая доля сделки в учёте (нет — 0).
fn own(core: &Core, id: &str) -> Decimal {
    mem(core, id).credit.unwrap().share.unwrap_or_default()
}

async fn settle(core: &Core, x: &Deal, mode: Unread) -> bool {
    let mut x = x.clone();
    reconcile_as(core, &mut x, mode).await
}

/// K13: i зачислена раньше j, у каждой 100, на счёте видно 100. Сначала i, потом j: 100 и 0.
#[test]
fn two_deals_never_share_same_coins_in_order() {
    big(async {
        let (core, _) = live("k13a-660", "100", 300).await;
        let (i, j) = (
            deal("660-I1", "xt", "100", "0", 0),
            deal("660-J1", "xt", "100", "0", 1),
        );
        save(&core, &[&i, &j]).await;
        assert!(settle(&core, &i, Unread::Stuck).await);
        assert!(!settle(&core, &j, Unread::Stuck).await, "монет для j нет");
        assert_eq!(own(&core, "660-I1"), d("100"));
        assert_eq!(own(&core, "660-J1"), Decimal::ZERO);
        assert_eq!(mem(&core, "660-J1").step, Step::WaitingHuman);
    });
}

/// K13: j первой по кнопке (ждать нельзя) — на счёте монеты i, j получает 0 и алерт; i — свои 100.
#[test]
fn button_first_leaves_coins_to_the_earlier() {
    big(async {
        let (core, _) = live("k13b-660", "100", 300).await;
        let (i, j) = (
            deal("660-I2", "xt", "100", "0", 0),
            deal("660-J2", "xt", "100", "0", 1),
        );
        save(&core, &[&i, &j]).await;
        assert!(!settle(&core, &j, Unread::Button).await);
        assert_eq!(own(&core, "660-J2"), Decimal::ZERO);
        assert_eq!(mem(&core, "660-J2").step, Step::WaitingHuman);
        assert!(settle(&core, &i, Unread::Stuck).await);
        assert_eq!(own(&core, "660-I2"), d("100"));
    });
}

/// K13: обе в поведении Wait, баланс сначала не читается (fact_wait.rs), потом читается: j ждёт свой депозит, i берёт
/// видимые 100; второй депозит пришёл — j получает свои 100.
#[test]
fn wait_mode_decides_only_under_lock() {
    big(async {
        let (core, stand) = live("k13c-660", "не число", 20_000).await;
        let (i, j) = (
            deal("660-I3", "xt", "100", "0", 0),
            deal("660-J3", "xt", "100", "0", 1),
        );
        save(&core, &[&i, &j]).await;
        let run = |x: Deal| {
            let c = core.clone();
            tokio::spawn(async move { settle(&c, &x, Unread::Wait).await })
        };
        let (hj, hi) = (run(j), run(i));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            own(&core, "660-I3"),
            Decimal::ZERO,
            "не прочитан — не решаем"
        );
        *stand.btc.lock().unwrap() = "100".into();
        assert!(hi.await.unwrap());
        assert_eq!(own(&core, "660-I3"), d("100"));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(own(&core, "660-J3"), Decimal::ZERO, "j ждёт свой депозит");
        *stand.btc.lock().unwrap() = "200".into();
        assert!(hj.await.unwrap());
        assert_eq!(own(&core, "660-J3"), d("100"));
    });
}

/// K7: ожидание отменено (задача снята) — ничего не записано, следующий вход ждёт и решает заново.
#[test]
fn cancelled_wait_leaves_deal_pending() {
    big(async {
        let (core, stand) = live("k7-660", "0", 20_000).await;
        let x = deal("660-C1", "xt", "100", "0", 0);
        save(&core, &[&x]).await;
        let (c, y) = (core.clone(), x.clone());
        let h = tokio::spawn(async move { settle(&c, &y, Unread::Stuck).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        h.abort();
        let _ = h.await;
        assert!(arb::core::credit_fact::pending(&mem(&core, "660-C1")));
        *stand.btc.lock().unwrap() = "100".into();
        let x = mem(&core, "660-C1");
        assert!(settle(&core, &x, Unread::Stuck).await);
        assert_eq!(own(&core, "660-C1"), d("100"));
    });
}

/// Ответ владельца В1: остаток решается без прежних монет счёта; на счёте только они — фантом закрывается, а не идёт
/// человеку.
#[test]
fn old_coins_do_not_go_to_rests() {
    big(async {
        let (core, stand) = live("v1-660", "10", 300).await;
        let make = |id: &str, qty: &str, r: &str| {
            let mut a = deal(id, "xt", "8", "3", 0);
            confirm(&mut a, d(qty), Basis::Balance);
            set_rest(&mut a, d(r));
            a.step = Step::Halted;
            a
        };
        let a = make("660-R1", "5", "3");
        save(&core, &[&a]).await;
        arb::core::credit_rest_park::round(&core, &a.at).await;
        let m = mem(&core, "660-R1");
        assert_eq!((m.qty, rest(&m)), (d("7"), None), "10 − прежние 3");
        let mut gone = m;
        gone.step = Step::Closed;
        gone.qty = Decimal::ZERO;
        let b = make("660-R2", "0", "3");
        save(&core, &[&gone, &b]).await;
        *stand.btc.lock().unwrap() = "3".into();
        arb::core::credit_rest_park::round(&core, &b.at).await;
        assert_eq!(mem(&core, "660-R2").step, Step::Closed);
    });
}

/// Снимок посторонних устарел: было 100, человек продал их на сайте биржи, на счёте 60 — подтверждённые 50 целы, сделка
/// не закрыта; прежним остатком считается только добавка сверх них.
#[test]
fn stale_snapshot_does_not_cut_confirmed_coins() {
    big(async {
        let (core, _) = live("b2-660", "60", 300).await;
        let mut a = deal("660-R3", "xt", "60", "100", 0);
        confirm(&mut a, d("50"), Basis::Balance);
        set_rest(&mut a, d("10"));
        a.step = Step::Halted;
        save(&core, &[&a]).await;
        arb::core::credit_rest_park::round(&core, &a.at).await;
        let m = mem(&core, "660-R3");
        assert_eq!((m.step, m.qty, rest(&m)), (Step::Halted, d("50"), None));
    });
}
