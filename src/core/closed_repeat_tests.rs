//! Файл: core/closed_repeat_tests.rs
//! Что проверяет: решение 670 — повтор закрытой продажи в режиме «Ожидание» (сцена — closed_flow_tests.rs):
//! - прежняя попытка вошла после перестройки цепи и продала часть: остаток продаётся, а она второй раз не засчитывается;
//! - срок «Ожидания» истёк, продажа не вошла: повторяется сразу, без нового срока.
//!
//! Кто вызывает: cargo test. От чего зависит: closed_wait.rs, closed_rule.rs, closed_late.rs, stuck.rs. Настройки: числа теста.

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::json;

use super::closed_flow_tests::{deal, earlier, selling, stand};
use super::engine::Core;
use super::stuck_reason::StuckReason;
use super::{ledger, remain_fact, stuck};
use crate::settings::scope::Scope;

/// «Ожидание» со сроком `ms`.
async fn waiting(core: &Core, ms: u64) {
    for (name, v) in [("stuck.mode", json!("wait")), ("stuck.wait_ms", json!(ms))] {
        core.inner.deps.settings.set(name, Scope::Global, Some(v), "тест").await.unwrap();
    }
}

#[tokio::test]
async fn a_late_sale_of_a_part_is_counted_once() {
    let (core, dex) = stand("flow670-part").await;
    waiting(&core, 200).await;
    let mut d = selling("д670-часть");
    ledger::save(&core, &d).await;
    {
        // На кошельке меньше остатка и после засчёта: сверка спрашивает прежние попытки ещё раз.
        let mut s = dex.0.lock().unwrap();
        (s.coin, s.landed, s.part) = (Decimal::from(500), true, Some(Decimal::from(400)));
    }
    earlier(&d);
    let all = remain_fact::reconcile(&core, &mut d);
    assert!(!tokio::time::timeout(Duration::from_secs(20), all).await.expect("остаток продан"));
    let d = deal(&core, &d.id);
    let sold: Vec<Decimal> = d.sells.iter().map(|r| r.filled_qty).collect();
    assert_eq!(sold, [Decimal::from(400), Decimal::from(500)], "{:?}", d.timeline);
}

#[tokio::test]
async fn a_sale_after_the_wait_goes_on_without_a_new_wait() {
    let (core, dex) = stand("flow670-wait").await;
    waiting(&core, 500).await;
    let d = selling("д670-срок");
    let id = d.id.clone();
    ledger::save(&core, &d).await;
    {
        let mut s = dex.0.lock().unwrap();
        // Продажа убыточна: режим ждёт весь срок, затем продаёт по рынку.
        s.price = Decimal::new(1, 3);
        s.misses.insert(id.clone(), 2);
    }
    let c = core.clone();
    let job = tokio::spawn(async move { stuck::handle(&c, d, StuckReason::Unprofitable).await });
    for _ in 0..1_000 {
        if !dex.0.lock().unwrap().sales.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Новый срок, если бы его начали, — десять минут.
    waiting(&core, 600_000).await;
    tokio::time::timeout(Duration::from_secs(20), job).await.expect("нового срока нет").unwrap();
    let tried: Vec<bool> = dex.0.lock().unwrap().sales.iter().map(|s| s.1).collect();
    assert_eq!(tried, [false, false, true]);
    let d = deal(&core, &id);
    assert_eq!((d.sells.len(), d.qty), (1, Decimal::ZERO), "{:?}", d.timeline);
    assert_eq!(d.timeline.iter().filter(|(_, t)| t.starts_with("Застрявшая монета (")).count(), 1);
}
