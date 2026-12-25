//! Файл: core/return_wait_tests/again.rs
//! Что делает: решение 681, повторный выбор выхода — когда перевод говорит «вывод не запрашивался» и сколько раз читает счёт
//! (проверка механизма на синтетических площадках venue.rs); где живёт отметка «выход уже выбран заново» (Deal.reselected): только в копии задачи, не в учёте
//! и не в алерте; когда повторный выбор разрешён; что остаётся после перезапуска на каждом шаге возврата.
//! Кто вызывает: cargo test. От чего зависит: core/return_wait_tests/mod.rs, core/return_again.rs, core/manual.rs.

use std::sync::atomic::Ordering;

use super::go::broken_after;
use super::venue::Reply;
use super::*;
use crate::core::return_again::{allowed, once, trip};
use crate::core::return_prep::waiting;
use crate::core::{ledger, manual};
use crate::gateway::errors::ErrorCode;

/// «Вывод не запрашивался» — только после доказанного «не ушёл». Нет ответа, «не попал в блок» без отмены и отказ
/// площадки — нет.
#[tokio::test]
async fn only_a_proven_unsent_transfer_allows_the_second_choice() {
    use ErrorCode::{TxNotIncluded, Unreachable, WithdrawLocked, WithdrawRejected};
    for (n, reply, code, want) in [
        (23, Reply::Fail(Unreachable), Unreachable, false),
        (24, Reply::Loose, TxNotIncluded, false),
        (25, Reply::Fail(WithdrawRejected), WithdrawRejected, false),
        (26, Reply::Fail(WithdrawLocked), WithdrawLocked, true),
    ] {
        let t = trip(&pair(n)[0].id, false);
        let (_, asked) = broken_after(n, reply, code).await;
        assert_eq!((asked, t.end()), (1, want), "{code:?}");
    }
}

/// Повторный выбор читает счёт один раз; без отметки (и у кнопки) — до предела. Вывода нет ни там, ни там.
#[tokio::test]
async fn second_choice_reads_the_account_once() {
    let deals = pair(17);
    let s = stand(17, 1, &deals[..1]).await;
    *s.stage.locked.lock().unwrap() = Decimal::ONE;
    let t = trip(&deals[0].id, true);
    assert!(send(&s.core, &deals[0].id).await.is_err());
    assert_eq!(s.stage.reads.swap(0, Ordering::SeqCst), 1);
    assert!(t.end() && !once(&deals[0].id));
    assert!(send(&s.core, &deals[0].id).await.is_err());
    assert!(s.stage.reads.load(Ordering::SeqCst) > 1);
    assert!(s.stage.calls.lock().unwrap().is_empty());
}

/// Учёт и алерт (все три пути) отдают кнопке сделку без отметки: перегон кнопкой ждёт чистого счёта как обычно.
#[tokio::test]
async fn ledger_and_alerts_drop_the_mark() {
    let mut d = pair(20)[0].clone();
    let s = stand(20, 1, &[]).await;
    d.reselected = true;
    d.recounted = true; // Решение 682: отметка пересчёта — по тем же правилам.
    ledger::save(&s.core, &d).await;
    {
        let deals = lk(&s.core.inner.deals);
        assert!(!deals[&d.id].reselected && !deals[&d.id].recounted);
    }
    let why = || "тест".to_string();
    manual::raise_alert(&s.core, d.clone(), None, why(), None).await;
    manual::raise_quoted(&s.core, d.clone(), None, why(), None).await;
    manual::raise_balance_recovery(&s.core, d.clone(), why()).await;
    let alerts = lk(&s.core.inner.alerts);
    assert_eq!(alerts.len(), 3);
    assert!(alerts.values().all(|(_, x)| !x.reselected && !x.recounted));
}

/// Повторный выбор — один, и только если сделку никто не тронул.
#[tokio::test]
async fn second_choice_is_allowed_once_and_only_to_the_owner() {
    let d = pair(21)[0].clone();
    let s = stand(21, 1, std::slice::from_ref(&d)).await;
    let ok = |d: &Deal| allowed(&s.core, d, &v("bsc_dex"), &v("mexc"));
    assert!(ok(&d));
    let mut again = d.clone();
    again.reselected = true;
    assert!(!ok(&again));
    let edit = |f: &dyn Fn(&mut Deal)| {
        let mut x = d.clone();
        f(&mut x);
        lk(&s.core.inner.deals).insert(x.id.clone(), x);
        ok(&d)
    };
    assert!(!edit(&|x| x.step = Step::Halted), "остановил человек");
    assert!(!edit(&|x| x.qty -= Decimal::ONE));
    assert!(!edit(&|x| x.transit_to = Some(v("gate"))));
    assert!(!edit(&|x| x.at = v("mexc")));
    assert!(edit(&|_| ()));
    lk(&s.core.inner.deals).remove(&d.id);
    assert!(!ok(&d));
}

/// Перезапуск: возврат готовился, вывод запрошен, выход выбирался заново — сделка остановлена, признака нет, вывода нет.
#[tokio::test]
async fn restart_halts_every_step_of_the_return() {
    let [ready, mut again] = pair(22);
    (again.step, again.transit_to, again.reselected) = (Step::Stuck, None, true);
    let s = stand(22, 1, &[ready.clone(), again.clone()]).await;
    let core = crate::core::test_core::open(&s.path).await;
    for id in [&ready.id, &again.id] {
        let d = lk(&core.inner.deals)[id].clone();
        assert_eq!(d.step, Step::Halted);
        assert!(!d.reselected && !waiting(id, &v("mexc")));
    }
    assert!(s.stage.calls.lock().unwrap().is_empty());
}
