//! Файл: core/sale_reverted_tests.rs
//! Что проверяет: решение 671 — продажа на DEX откатилась в блоке, рабочим путём ядра на площадке closed_test_venue.rs:
//! - откат — повтор — продано; газ отката в затратах сделки один раз; счётчик повторов вырос на один;
//! - монет на кошельке нет или меньше учёта — человеку, второй продажи нет;
//! - предел stuck.unsent_retries_max: затем продажа здесь один раз, затем человек;
//! - кнопка человека, повторы выключены, исход неизвестен, откат разрешения или бандла нескольких свопов — человеку;
//! - откаты одной сделки — одна «ошибка площадки подряд», другой сделки — ещё одна;
//! - «Беру на себя» во время откатившейся попытки: монета у человека, газ отката — в затратах один раз.
//!
//! Записи откатов DIA и POWR в tests/data нет. Текст отказа — дословно из хронологии этих сделок, исход и газ транзакции заданы тестом.
//! Кто вызывает: cargo test. От чего зависит: sell_unsent.rs, op_error.rs, closed_flow_tests.rs (сцена). Настройки: числа теста.

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::json;

use super::closed_flow_tests::{deal, selling, stand};
use super::closed_test_venue::{Dex, REVERTED, reverted};
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;
use super::stack_depth::on_worker;
use super::sell::{self, BUTTON};
use super::sell_unsent::{Retry, decide};
use super::ledger;
use crate::core::types::{ChainTx, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::settings::scope::Scope;

/// Ядро, площадка с `n` откатами и сделка; предел повторов — `max`.
async fn scene(tag: &str, n: u32, max: u32) -> (Core, Dex, Deal) {
    let (core, dex) = stand(&format!("revert671-{tag}")).await;
    for (name, v) in [("stuck.mode", json!("wait")), ("stuck.wait_ms", json!(100)), ("stuck.unsent_retries_max", json!(max))] {
        core.inner.deps.settings.set(name, Scope::Global, Some(v), "тест").await.unwrap();
    }
    let d = selling(&format!("д671-{tag}"));
    dex.0.lock().unwrap().reverts.insert(d.id.clone(), n);
    ledger::save(&core, &d).await;
    (core, dex, d)
}

/// Продажа своей задачей до конца. Возвращает: (исполнена ли каждая попытка, сделка).
async fn sold(core: &Core, dex: &Dex, d: Deal, button: bool) -> (Vec<bool>, Deal) {
    let (c, id) = (core.clone(), d.id.clone());
    let job = tokio::spawn(async move {
        if button { sell::market(&c, d, BUTTON).await } else { sell::sell_or_stuck(&c, d).await }
    });
    tokio::time::timeout(Duration::from_secs(20), job).await.expect("продажа кончилась").unwrap();
    let tried = dex.0.lock().unwrap().sales.iter().map(|s| s.1).collect();
    (tried, deal(core, &id))
}

fn lines(d: &Deal, part: &str) -> usize {
    d.timeline.iter().filter(|(_, t)| t.contains(part)).count()
}

/// Ошибка продажи: код и исход транзакции.
fn failed(code: ErrorCode, outcome: TxOutcome) -> OpError {
    OpError::from(&GatewayError::new(code, None, REVERTED).with_tx(ChainTx { outcome, ..reverted() }).swap_reverted())
}

#[test]
fn a_reverted_sale_is_sold_again() {
    on_worker(async {
        let (core, dex, d) = scene("повтор", 1, 3).await;
        let (tried, d) = sold(&core, &dex, d, false).await;
        assert_eq!(tried, [false, true], "{:?}", d.timeline);
        assert_eq!((d.qty, d.sells.len(), d.unsent_retries), (Decimal::ZERO, 1, 1));
        assert_eq!(lines(&d, "откат обмена 0.0001"), 1, "газ отката — в затратах один раз: {:?}", d.timeline);
        assert!(lines(&d, "откатилась в блоке, газ сгорел") > 0);
        assert_eq!(lines(&d, "не ушла в сеть"), 0, "{:?}", d.timeline);
    });
}

#[test]
fn without_all_the_coins_a_human_decides() {
    on_worker(async {
        for (tag, coin) in [("пусто", 0), ("мало", 999)] {
            let (core, dex, d) = scene(tag, 1, 3).await;
            dex.0.lock().unwrap().coin = Decimal::from(coin);
            let (tried, d) = sold(&core, &dex, d, false).await;
            assert_eq!((tried, d.step), (vec![false], Step::WaitingHuman), "{tag}: {:?}", d.timeline);
            assert_eq!((d.qty, d.unsent_retries), (Decimal::from(1_000), 0), "учёт прежний");
            assert!(lines(&d, "строгая сверка") > 0, "{:?}", d.timeline);
        }
    });
}

#[test]
fn the_common_limit_ends_the_chain() {
    on_worker(async {
        let (core, dex, d) = scene("предел", 10, 1).await;
        let (tried, d) = sold(&core, &dex, d, false).await;
        // Первая, один повтор, продажа здесь — и человек.
        assert_eq!((tried, d.step), (vec![false; 3], Step::WaitingHuman), "{:?}", d.timeline);
        assert_eq!(lines(&d, "откат обмена 0.0001"), 3);
        assert_eq!(lines(&d, "повторы исчерпаны (stuck.unsent_retries_max = 1) — ждём"), 1, "{:?}", d.timeline);
        assert_eq!(lines(&d, "не ушла в сеть"), 0);
    });
}

#[test]
fn a_reverted_sale_of_the_button_goes_to_the_human() {
    on_worker(async {
        let (core, dex, d) = scene("кнопка", 1, 3).await;
        let (tried, d) = sold(&core, &dex, d, true).await;
        assert_eq!((tried, d.step, d.unsent_retries), (vec![false], Step::WaitingHuman, 0), "{:?}", d.timeline);
    });
}

#[test]
fn only_a_proven_revert_is_repeated() {
    on_worker(async {
        let (core, _, d) = scene("разбор", 0, 2).await;
        let revert = failed(ErrorCode::SwapReverted, TxOutcome::Reverted);
        assert!(revert.reverted() && !revert.cancel_confirmed() && !revert.retry_safe() && !revert.not_included_free());
        assert_eq!(decide(&core, &d, &revert, "выгодно"), Retry::Go { pause_ms: 0 });
        assert_eq!(decide(&core, &d, &revert, BUTTON), Retry::No);
        for (code, outcome) in [
            (ErrorCode::OutcomeUnknown, TxOutcome::Reverted),
            (ErrorCode::OutcomeUnknown, TxOutcome::Pending),
            (ErrorCode::OutcomeUnknown, TxOutcome::Replaced),
            (ErrorCode::SwapReverted, TxOutcome::Included),
            (ErrorCode::SwapReverted, TxOutcome::Pending),
            (ErrorCode::SwapReverted, TxOutcome::Replaced),
        ] {
            assert_eq!(decide(&core, &d, &failed(code, outcome), "выгодно"), Retry::No, "{code:?} {outcome:?}");
        }
        // Откат разрешения и бандла нескольких свопов: код и факт те же, метки «обмен откатился» нет.
        let bare = GatewayError::new(ErrorCode::SwapReverted, None, "Разрешение (approve) не прошло: Reverted").with_tx(reverted());
        let bundle = bare.clone().swap_reverted().unproven();
        for e in [bare, bundle] {
            assert_eq!(decide(&core, &d, &OpError::from(&e), "выгодно"), Retry::No, "{}", e.message);
        }
        // Предел: продажа здесь — один раз.
        let tired = |n| Deal { unsent_retries: n, ..d.clone() };
        assert_eq!(decide(&core, &tired(2), &revert, "выгодно"), Retry::Here { max: 2 });
        assert_eq!(decide(&core, &tired(3), &revert, "выгодно"), Retry::Exhausted { max: 2 });
        // Повторы выключены — как до решения.
        core.inner.deps.settings.set("stuck.unsent_retries_max", Scope::Global, Some(json!(0)), "тест").await.unwrap();
        assert_eq!(decide(&core, &d, &revert, "выгодно"), Retry::No);
    });
}

#[test]
fn reverts_of_one_deal_are_one_error_of_the_venue() {
    on_worker(async {
        let (core, dex, d) = scene("счёт", 10, 1).await;
        let venue = d.at.clone();
        core.inner.deps.settings.set("risk.max_errors_in_row", Scope::Venue(venue.0.clone()), Some(json!(2)), "тест").await.unwrap();
        let seen = |core: &Core| {
            let r = lk(&core.inner.risk);
            (r.errors_in_row.get(&venue).copied(), r.venue_paused.contains_key(&venue))
        };
        let (tried, _) = sold(&core, &dex, d, false).await;
        assert_eq!(tried.len(), 3);
        assert_eq!(seen(&core), (Some(1), false), "три отката одной сделки");
        // Откат другой сделки — вторая ошибка подряд: пауза, как раньше.
        let mut other = selling("д671-счёт-другая");
        other.at = venue.clone();
        dex.0.lock().unwrap().reverts.insert(other.id.clone(), 1);
        core.inner.deps.settings.set("stuck.unsent_retries_max", Scope::Global, Some(json!(0)), "тест").await.unwrap();
        ledger::save(&core, &other).await;
        sold(&core, &dex, other, false).await;
        assert_eq!(seen(&core), (Some(2), true));
    });
}

#[test]
fn a_human_takes_the_coin_of_a_reverted_sale() {
    on_worker(async {
        let (core, dex, d) = scene("забрать", 1, 3).await;
        dex.0.lock().unwrap().take = true;
        let id = d.id.clone();
        let (tried, d) = sold(&core, &dex, d, false).await;
        assert_eq!((tried, d.step), (vec![false], Step::TakenOver), "{:?}", d.timeline);
        let held: Vec<Decimal> = lk(&core.inner.holdings).values().filter(|(h, _)| h.deal_id == id).map(|(h, _)| h.qty).collect();
        assert_eq!(held, [Decimal::from(1_000)]);
        assert_eq!(lines(&d, "откат обмена 0.0001"), 1, "{:?}", d.timeline);
    });
}
