//! Файл: core/closed_repeat_tests.rs
//! Что проверяет: решение 670 — повтор закрытой продажи в режиме «Ожидание» (сцена — closed_flow_tests.rs):
//! - прежняя попытка вошла после перестройки цепи и продала часть: остаток продаётся, а она второй раз не засчитывается;
//! - срок «Ожидания» истёк, продажа не вошла: повторяется сразу, без нового срока;
//! - продажа «стало выгодно» не вошла, и цена упала: «Ожидание» кончается в первоначальный срок;
//! - «Продать и перегнать» продавала часть: после невходов — снова оценка площадок и часть, а не всё количество;
//! - повторный выбор выхода (681) находит вошедшую прежнюю попытку и засчитывает её.
//!
//! Кто вызывает: cargo test. От чего зависит: closed_{wait, rule, term, late}.rs, return_again.rs, stuck.rs, manual_relay.rs. Настройки: числа теста.

use std::time::{Duration, Instant};

use rust_decimal::Decimal;
use serde_json::json;

use super::closed_flow_tests::{deal, earlier, selling, stand};
use super::deal::Step;
use super::engine::Core;
use super::op_error::OpError;
use super::stack_depth::on_worker;
use super::stuck_reason::StuckReason;
use super::{ledger, relay_part, remain_fact, return_again, stuck};
use crate::core::types::VenueId;
use crate::settings::scope::Scope;

/// «Ожидание» со сроком `ms`.
async fn waiting(core: &Core, ms: u64) {
    for (name, v) in [("stuck.mode", json!("wait")), ("stuck.wait_ms", json!(ms))] {
        core.inner.deps.settings.set(name, Scope::Global, Some(v), "тест").await.unwrap();
    }
}

#[test]
fn a_late_sale_of_a_part_is_counted_once() {
    on_worker(async {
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
    });
}

#[test]
fn a_sale_after_the_wait_goes_on_without_a_new_wait() {
    on_worker(async {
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
    });
}

#[test]
fn a_missed_profitable_sale_keeps_the_first_term_of_the_wait() {
    on_worker(async {
        let (core, dex) = stand("flow670-term").await;
        waiting(&core, 4_000).await;
        let d = selling("д670-прежний-срок");
        let (id, coin) = (d.id.clone(), d.direction.asset.clone());
        ledger::save(&core, &d).await;
        dex.0.lock().unwrap().misses.insert(id.clone(), 1);
        let began = Instant::now();
        let c = core.clone();
        let job = tokio::spawn(async move { stuck::handle(&c, d, StuckReason::Unprofitable).await });
        // Тик монеты посреди срока: выгодно, продажа уходит и не входит; цена падает.
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        for _ in 0..200 {
            core.inner.coin_ticks.send(coin.clone()).ok();
            tokio::time::sleep(Duration::from_millis(10)).await;
            let mut s = dex.0.lock().unwrap();
            if !s.sales.is_empty() {
                s.price = Decimal::new(1, 3);
                break;
            }
        }
        tokio::time::timeout(Duration::from_secs(20), job).await.expect("ожидание кончилось").unwrap();
        let took = began.elapsed();
        let tried: Vec<bool> = dex.0.lock().unwrap().sales.iter().map(|s| s.1).collect();
        assert_eq!(tried, [false, true]);
        assert!(took >= Duration::from_millis(3_900), "раньше срока по рынку не продаёт: {took:?}");
        // Новый срок начинается новым входом в режим, а вход один.
        let d = deal(&core, &id);
        assert_eq!(d.qty, Decimal::ZERO);
        assert_eq!(d.timeline.iter().filter(|(_, t)| t.starts_with("Застрявшая монета (")).count(), 1, "{:?}", d.timeline);
    });
}

#[test]
fn a_missed_part_of_the_button_goes_back_to_the_choice_of_venues() {
    on_worker(async {
        let (core, dex) = stand("flow670-button-part").await;
        let d = selling("д670-кнопка-часть");
        let id = d.id.clone();
        ledger::save(&core, &d).await;
        let part = Decimal::from(400);
        {
            let mut s = dex.0.lock().unwrap();
            // На кошельке меньше учёта: перед новой оценкой площадок остаток сверяется.
            (s.depth, s.coin) = (Some(part), Decimal::from(900));
            s.misses.insert(id.clone(), 1);
        }
        let sale = relay_part::market(&core, d, part, false);
        tokio::time::timeout(Duration::from_secs(20), sale).await.expect("продано");
        let sales: Vec<(bool, Decimal)> = dex.0.lock().unwrap().sales.iter().map(|s| (s.1, s.2)).collect();
        let d = deal(&core, &id);
        assert_eq!(sales, [(false, part), (true, part), (true, part), (true, Decimal::from(100))], "{:?}", d.timeline);
        assert_eq!((d.sells.len(), d.qty), (3, Decimal::ZERO));
        // Невход газа не стоил: повторы stuck.unsent_retries_max не тратятся.
        assert_eq!(d.unsent_retries, 0);
    });
}

/// Решение 681: перегон не отправлен, выход выбирается заново, а своих монет на кошельке нет — вошла прежняя закрытая продажа. Она
/// засчитана: сделка не остановлена, второй продажи нет. Во втором случае на кошельке столько же монет другой сделки — они недостачу не прячут.
#[test]
fn the_second_choice_of_the_exit_counts_a_late_sale() {
    on_worker(async {
        for foreign in [0, 1_000] {
            let (core, dex) = stand(&format!("flow681-late-{foreign}")).await;
            let d = selling(&format!("д681-поздняя-{foreign}"));
            let id = d.id.clone();
            ledger::save(&core, &d).await;
            if foreign > 0 {
                ledger::save(&core, &selling("д681-чужая")).await;
            }
            {
                let mut s = dex.0.lock().unwrap();
                (s.coin, s.landed) = (Decimal::from(foreign), true);
            }
            earlier(&d);
            let (e, to) = (OpError::from("счёт получателя не чист".to_string()), VenueId("mexc".into()));
            let run = return_again::run(&core, d, &to, &e, true);
            tokio::time::timeout(Duration::from_secs(20), run).await.expect("засчитана");
            let d = deal(&core, &id);
            assert_eq!((d.sells.len(), d.qty, d.proceeds), (1, Decimal::ZERO, Decimal::from(1_000)), "{:?}", d.timeline);
            assert!(d.step != Step::Halted && dex.0.lock().unwrap().sales.is_empty(), "{:?}", d.timeline);
        }
    });
}
