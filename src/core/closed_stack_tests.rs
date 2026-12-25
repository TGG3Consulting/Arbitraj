//! Файл: core/closed_stack_tests.rs
//! Что проверяет: решение 670 — закрытая продажа возвращается ядру много раз подряд, и стек от этого не растёт (closed_next.rs, цикл
//! sell_loop.rs; образец — tests/core_sell_loop_t175.rs). Настоящая цепочка ядра на площадке closed_test_venue.rs, по каждому правилу
//! повтора (closed_rule.rs), на рабочем потоке tokio со стеком 2 МиБ — как у бота. Переполнение роняет весь процесс теста.
//! Первая продажа — без цикла над ней, как у executor.rs: он начинается внутри неё.
//! Кто вызывает: cargo test. От чего зависит: closed_{next, wait, term}.rs, closed_flow_tests.rs (сцена). Настройки: числа теста.

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::json;
use tokio::time::Instant;

use super::closed_flow_tests::{deal, earlier, selling, stand};
use super::closed_wait::STUCK;
use super::deal::Step;
use super::remeasure::PROFITABLE_OPEN;
use super::sell_loop::Job;
use super::stuck_reason::StuckReason;
use super::{closed_next, ledger, remain_fact};
use crate::gateway::closed_past;
use crate::settings::scope::Scope;

/// Стек рабочего потока tokio по умолчанию.
const STACK: usize = 2 * 1024 * 1024;

/// Сколько раз подряд продажа возвращается.
const N: u32 = 60;

/// Чем начинается и повторяется продажа — по правилам closed_rule.rs.
#[derive(Debug, Clone, Copy)]
enum Start {
    Entry,
    AfterRelay,
    Market,
    Button,
    Part,
    Wait,
    Threshold,
}

/// Тело — на рабочем потоке. Паника тела — паника теста.
fn on_worker(body: impl Future<Output = ()> + Send + 'static) {
    let mut rt = tokio::runtime::Builder::new_multi_thread();
    let rt = rt.worker_threads(1).thread_stack_size(STACK).enable_all().build().unwrap();
    rt.block_on(async move { tokio::spawn(body).await.unwrap() });
}

/// N возвратов подряд, затем продано всё.
fn chain(start: Start) {
    on_worker(async move {
        let (core, dex) = stand(&format!("stack670-{start:?}")).await;
        let mut d = selling(&format!("д670-стек-{start:?}"));
        let id = d.id.clone();
        {
            let mut s = dex.0.lock().unwrap();
            s.quick = true;
            s.misses.insert(id.clone(), N);
            // Порог: продажа убыточна, но в его пределах.
            if matches!(start, Start::Threshold) {
                s.price = Decimal::new(1, 3);
            }
            if matches!(start, Start::Part) {
                s.depth = Some(Decimal::from(400));
            }
        }
        let mode = if matches!(start, Start::Threshold) { "loss_limit" } else { "wait" };
        for (name, v) in [("stuck.mode", json!(mode)), ("stuck.wait_ms", json!(600_000)), ("stuck.max_loss_pct", json!("100"))] {
            core.inner.deps.settings.set(name, Scope::Global, Some(v), "тест").await.unwrap();
        }
        if matches!(start, Start::Market | Start::Wait | Start::Threshold) {
            d.step = Step::Stuck;
            d.note(format!("{STUCK}тест): режим {mode}"));
        }
        ledger::save(&core, &d).await;
        let first: Job = match start {
            Start::Entry => closed_next::entry(&core, d),
            Start::AfterRelay => closed_next::after_relay(&core, d),
            Start::Market => closed_next::market(&core, d, "ждали — выгодно не стало", PROFITABLE_OPEN),
            Start::Button => closed_next::button(&core, d),
            Start::Part => closed_next::relay(&core, d),
            Start::Wait => closed_next::wait(&core, d, (Instant::now() + Duration::from_secs(600), 600_000)),
            Start::Threshold => closed_next::mode(&core, d, StuckReason::Unprofitable),
        };
        tokio::time::timeout(Duration::from_secs(120), first).await.expect("цепочка кончилась");
        let missed = dex.0.lock().unwrap().sales.iter().filter(|s| !s.1).count();
        let d = deal(&core, &id);
        assert_eq!((missed, d.qty), (N as usize, Decimal::ZERO), "{start:?}: {:?}", d.timeline.last());
    });
}

#[test]
fn entry_sale_returns_many_times() {
    chain(Start::Entry);
}

#[test]
fn sale_after_a_relay_returns_many_times() {
    chain(Start::AfterRelay);
}

#[test]
fn market_sale_returns_many_times() {
    chain(Start::Market);
}

#[test]
fn button_sale_returns_many_times() {
    chain(Start::Button);
}

#[test]
fn part_of_the_button_returns_many_times() {
    chain(Start::Part);
}

#[test]
fn sale_inside_the_wait_returns_many_times() {
    chain(Start::Wait);
}

#[test]
fn sale_by_the_threshold_returns_many_times() {
    chain(Start::Threshold);
}

/// Поздний вход прежней попытки учитывается внутри сверки остатка, а та — внутри режима: на том же стеке.
#[test]
fn a_late_sale_is_counted_on_the_worker_stack() {
    on_worker(async {
        let (core, dex) = stand("stack670-late").await;
        let mut d = selling("д670-стек-поздняя");
        ledger::save(&core, &d).await;
        {
            let mut s = dex.0.lock().unwrap();
            (s.coin, s.landed) = (Decimal::ZERO, true);
        }
        earlier(&d);
        assert!(!remain_fact::reconcile(&core, &mut d).await);
        assert_eq!(deal(&core, &d.id).qty, Decimal::ZERO);
        assert!(closed_past::past(&d.id).is_empty());
    });
}
