//! Файл: core/return_wait_tests/go.rs
//! Что делает: проверка механизма, не запись — решение 681, перевод целиком (transfers::send_trade) на синтетических
//! площадках venue.rs: порядок двух возвратов, временно заблокированные средства, попытка без ответа и срыв следующей (один
//! запрос вывода, исход неизвестен), отмена и паника, обычный перевод. Проверено только тестами.
//! Кто вызывает: cargo test; broken_after — again.rs. От чего зависит: core/return_wait_tests/mod.rs, venue.rs.

use std::time::Duration;

use super::venue::Reply;
use super::*;
use crate::core::return_prep::waiting;
use crate::gateway::errors::ErrorCode;
use crate::gateway::rules::{Rule, RuleAction, RuleScope};

const LONG: Duration = Duration::from_secs(60);

async fn nap(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Перевод отдельной задачей.
fn start(s: &Stand, d: &Deal) -> tokio::task::JoinHandle<Result<(), OpError>> {
    let (core, id) = (s.core.clone(), d.id.clone());
    tokio::spawn(async move { send(&core, &id).await })
}

/// Запросы вывода: сделки по порядку. Признак в миг запроса не стоял ни у одной.
fn calls(s: &Stand) -> Vec<String> {
    let all = s.stage.calls.lock().unwrap();
    assert!(all.iter().all(|c| !c.flagged), "признак снят до запроса");
    all.iter().map(|c| c.deal.clone()).collect()
}

/// Правило шлюза «повторить один раз» для кода.
async fn retry(s: &Stand, event: ErrorCode) {
    let action = RuleAction::Retry { attempts: 1, pause_ms: 1 };
    let rule = Rule { id: 0, event, condition: None, action, scope: RuleScope::All, enabled: true };
    crate::storage::rules::create(&s.core.inner.deps.db, rule, "тест").await.unwrap();
}

/// Как в записи: у обеих прежние выводы ещё открыты, обе ждут. Чей вывод биржа закрыла первым, того сосед и уходит первым;
/// второй ждёт зачисления первого — и только потом уходит сам. Выводов ровно два.
async fn two_returns(n: u8, closed: usize) {
    let deals = pair(n);
    let s = stand(n, 50, &deals).await;
    let mut open = [Some(registry(&deals[0])), Some(registry(&deals[1]))];
    let tasks = [start(&s, &deals[0]), start(&s, &deals[1])];
    nap(150).await;
    assert!(calls(&s).is_empty());
    assert!(deals.iter().all(|d| waiting(&d.id, &v("mexc"))));
    open[closed] = None;
    let (first, second) = (&deals[1 - closed], &deals[closed]);
    while calls(&s).is_empty() {
        nap(1).await;
    }
    open[1 - closed] = None;
    for t in tasks {
        tokio::time::timeout(LONG, t).await.expect("взаимное ожидание").unwrap().unwrap();
    }
    assert_eq!(calls(&s), vec![first.id.clone(), second.id.clone()]);
    let free: Vec<Decimal> = s.stage.calls.lock().unwrap().iter().map(|c| c.free).collect();
    assert_eq!(free, vec![Decimal::ZERO, first.qty], "второй ушёл после прихода первого");
    assert!(deals.iter().all(|d| !waiting(&d.id, &v("mexc"))));
    // «Счёт занят» чередуется с настоящей причиной — строка журнала одна на сделку, а не на каждое чтение.
    let rows = s.core.inner.deps.journal.list(1000, None).await.unwrap();
    assert!(rows.iter().filter(|r| r.message.contains("счёт занят")).count() <= deals.len());
}

#[tokio::test]
async fn second_goes_first_when_the_first_withdrawal_is_closed() {
    two_returns(10, 0).await;
}

#[tokio::test]
async fn first_goes_first_when_the_second_withdrawal_is_closed() {
    two_returns(11, 1).await;
}

/// Три возврата сразу: уходят по очереди, каждый следующий — после прихода прежних. Выводов ровно три.
#[tokio::test]
async fn three_returns_go_one_by_one() {
    let [a, b] = pair(27);
    let mut c = b.clone();
    c.id = format!("{}C", b.id);
    (c.transfers[0].venue_ref, c.qty) = (format!("{}C", b.transfers[0].venue_ref), Decimal::from(1000));
    let deals = [a, b, c];
    let s = stand(27, 50, &deals).await;
    for t in deals.each_ref().map(|d| start(&s, d)) {
        tokio::time::timeout(LONG, t).await.expect("взаимное ожидание").unwrap().unwrap();
    }
    let mut order = calls(&s);
    let mut came = Decimal::ZERO;
    for x in s.stage.calls.lock().unwrap().iter() {
        assert_eq!(x.free, came, "прежние уже пришли");
        came += deals.iter().find(|d| d.id == x.deal).unwrap().qty;
    }
    order.sort();
    let mut all = deals.map(|d| d.id);
    all.sort();
    assert_eq!(order, all);
}

/// Средства у обеих временно заблокированы: повторы проходят, никто никого не ждёт до предела.
#[tokio::test]
async fn locked_funds_do_not_bring_the_deadlock_back() {
    let deals = pair(12);
    let s = stand(12, 50, &deals).await;
    set(&s.core, "transfer.locked_retry_ms", "bsc_dex", json!(30)).await;
    set(&s.core, "transfer.locked_retries_max", "bsc_dex", json!(5)).await;
    s.stage.replies.lock().unwrap().extend([Reply::Fail(ErrorCode::WithdrawLocked), Reply::Fail(ErrorCode::WithdrawLocked)]);
    for t in [start(&s, &deals[0]), start(&s, &deals[1])] {
        tokio::time::timeout(LONG, t).await.expect("взаимное ожидание").unwrap().unwrap();
    }
    assert_eq!(calls(&s).len(), 4, "два отказа и два вывода");
}

/// Первая попытка кончилась `reply`, вторая сорвалась на снимке счёта (locked). Возвращает: ошибку и сколько раз просили вывод.
pub(super) async fn broken_after(n: u8, reply: Reply, code: ErrorCode) -> (OpError, usize) {
    let deals = pair(n);
    let s = stand(n, 1, &deals[..1]).await;
    retry(&s, code).await;
    set(&s.core, "transfer.locked_retry_ms", "bsc_dex", json!(1)).await;
    set(&s.core, "transfer.locked_retries_max", "bsc_dex", json!(3)).await;
    s.stage.replies.lock().unwrap().push_back(reply);
    *s.stage.lock_after.lock().unwrap() = Some(Decimal::ONE);
    let e = send(&s.core, &deals[0].id).await.unwrap_err();
    assert!(!waiting(&deals[0].id, &v("mexc")));
    (e, calls(&s).len())
}

/// Условие выпуска: ответа на вывод нет, следующая попытка сорвана до запроса — исход неизвестен, второго запроса нет.
#[tokio::test]
async fn unanswered_withdrawal_stays_unknown() {
    let (e, asked) = broken_after(13, Reply::Fail(ErrorCode::Unreachable), ErrorCode::Unreachable).await;
    assert!(e.outcome_unknown() && e.message.contains("вывод не повторяем"), "{e}");
    assert_eq!(asked, 1);
}

/// Не попал в блок, отмены не было; средства временно заблокированы — прежняя ошибка: дальше проверка монет на месте.
#[tokio::test]
async fn known_outcome_keeps_the_old_error() {
    for (n, reply, code) in [
        (14, Reply::Loose, ErrorCode::TxNotIncluded),
        (15, Reply::Fail(ErrorCode::WithdrawLocked), ErrorCode::WithdrawLocked),
    ] {
        let (e, asked) = broken_after(n, reply, code).await;
        assert!(!e.outcome_unknown() && e.message.contains("возврат не отправлен"), "{e}");
        assert_eq!(asked, 1);
    }
}

/// Отмена до и во время запроса, паника в запросе: признака нет, сосед видит сделку «в пути».
#[tokio::test]
async fn cancel_and_panic_leave_no_flag() {
    let deals = pair(18);
    let s = stand(18, 50, &deals).await;
    let seen = || super::super::remain_others::on_account(&s.core, &deals[1], &v("mexc")).unclear;
    let me = vec![deals[0].id.clone()];
    *s.stage.locked.lock().unwrap() = Decimal::ONE;
    let t = start(&s, &deals[0]);
    nap(100).await;
    assert!(seen().is_empty());
    t.abort();
    assert!(t.await.unwrap_err().is_cancelled());
    assert_eq!(seen(), me);
    // Соседа убираем: он тоже в пути сюда и без признака не дал бы первой уйти.
    lk(&s.core.inner.deals).get_mut(&deals[1].id).unwrap().step = Step::Stuck;
    *s.stage.locked.lock().unwrap() = Decimal::ZERO;
    for (reply, panics) in [(Reply::Hang, false), (Reply::Panic, true)] {
        s.stage.replies.lock().unwrap().push_back(reply);
        let before = calls(&s).len();
        let t = start(&s, &deals[0]);
        while calls(&s).len() == before {
            nap(1).await;
        }
        assert_eq!(seen(), me, "запрос идёт — сделка видна");
        if !panics {
            t.abort();
        }
        assert_eq!(t.await.unwrap_err().is_panic(), panics);
        assert_eq!(seen(), me);
    }
}

/// Обычный перевод (прежнего вывода на эту биржу не было): признака нет ни на одном шаге.
#[tokio::test]
async fn ordinary_transfer_never_touches_the_flag() {
    let mut deals = pair(19);
    deals[0].transfers.clear();
    let s = stand(19, 50, &deals[..1]).await;
    let t = start(&s, &deals[0]);
    while !t.is_finished() {
        assert!(!waiting(&deals[0].id, &v("mexc")));
        nap(1).await;
    }
    t.await.unwrap().unwrap();
    assert_eq!(calls(&s), vec![deals[0].id.clone()]);
}
