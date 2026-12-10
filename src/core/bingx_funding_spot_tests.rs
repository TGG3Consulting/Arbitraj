//! Файл: core/bingx_funding_spot_tests.rs
//! Что делает: решение 515 на ОБЫЧНОМ пути BingX (без денежного круга; запись 518, Тигран 10.12.2026 — «деньги не
//! двигать, звать человека»). Цифры — живая GLMR 09.12.2026 (сырой журнал BingX, сервер; перенесены из
//! settlement_glmr_tests.rs): куплено 1 872 GLMR, зачислено 1 870,128 (нетто), вывод → 100437 (WithdrawLocked), BingX
//! перенёс монеты со Spot на Funding; вторая сделка купила те же 1 870,128 на Spot того же счёта. Снимок до первой
//! покупки: Spot 0,00000001 (свободно и всего), Funding без GLMR.
//! - proven на цифрах GLMR: только первая покупка целиком на Funding доказывает прирост; вторая на Spot или пыль после
//!   её продажи — None (перенесённый тест 5 из settlement_glmr_tests.rs);
//! - обычная сделка 1 после отказа вывода уходит в восстановление Spot/Funding (withdraw_recovery::start); на счёте
//!   сделка 2 с монетами на Spot — бот ничего не переводит и не продаёт (ни автопроверка, ни ручная проверка, ни
//!   «Продать сейчас» / «Продать и перегнать»), карточка видна человеку, количество и шаг сделки 1 прежние.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: test_core.rs, withdraw_recovery.rs, manual.rs, ledger.rs. Код 100437 → WithdrawLocked проверен на
//! записанном ответе BingX в tests/bingx_cat_recovery_boundary.rs (ядро адаптеры не импортирует). Моков нет.

use std::path::PathBuf;
use std::str::FromStr;

use rust_decimal::Decimal;

use super::deal::{Deal, Step};
use super::engine::lk;
use super::withdraw_recovery::{Balances, test_balances, test_proven};
use crate::core::types::{Asset, Direction, VenueId};

/// Зачислено первой покупкой GLMR (нетто) — то же количество купила вторая сделка.
const QTY: &str = "1870.128";
fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "arb-bingx-fs-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Снимок до первой покупки (22:32:02.947–02.969): Spot 0,00000001, Funding без GLMR.
fn before() -> Balances {
    let tiny = dec("0.00000001");
    test_balances([tiny, tiny, dec("0"), dec("0")], None)
}

/// Обычное направление BingX → BSC DEX (без плана круга).
fn direction() -> Direction {
    Direction {
        asset: Asset {
            chain: None,
            contract: None,
            ticker: "GLMR".into(),
        },
        buy_on: VenueId("bingx".into()),
        sell_on: VenueId("bsc_dex".into()),
    }
}

/// Сделка обычного пути на bingx с количеством QTY.
fn on_bingx(core: &super::Core, step: Step) -> Deal {
    let mut deal = super::ledger::open(core, &direction(), serde_json::json!({}), dec("0"), None);
    deal.step = step;
    deal.at = VenueId("bingx".into());
    deal.qty = dec(QTY);
    deal
}

fn recovery_alert(core: &super::Core, deal_id: &str) -> Option<(String, bool, bool)> {
    lk(&core.inner.alerts)
        .values()
        .find(|(a, _)| a.deal_id == deal_id && a.balance_recovery.is_some())
        .map(|(a, _)| {
            let s = a.balance_recovery.unwrap();
            (a.id.clone(), s.announced, s.funding_move_started)
        })
}

/// proven на цифрах GLMR: первая покупка целиком на Funding — перевод ровно 1 870,128; пришла вторая на Spot или
/// после её продажи осталась пыль 0,128 — прирост не равен позиции, ни перевода, ни продажи.
#[test]
fn glmr_balances_prove_only_the_first_purchase() {
    let (tiny, qty) = (dec("0.00000001"), dec(QTY));
    let b = before();
    let first = test_balances([tiny, tiny, qty, qty], None);
    assert_eq!(test_proven(&b, &first, qty), Some((dec("0"), qty)));
    let second = test_balances([tiny + qty, tiny + qty, qty, qty], None);
    assert_eq!(test_proven(&b, &second, qty), None);
    let dust = tiny + dec("0.128");
    let sold = test_balances([dust, dust, qty, qty], None);
    assert_eq!(test_proven(&b, &sold, qty), None);
}

/// Обычный путь: сделка 1 — монеты на Funding после отказа 100437, сделка 2 — те же монеты на Spot. Бот ничего не
/// двигает и зовёт человека.
#[tokio::test]
async fn ordinary_bingx_funding_then_spot_moves_nothing_and_calls_human() {
    let core = super::test_core::open(&dir()).await;
    // Сделка 2 20261209223216225GLMR: 1 870,128 на Spot той же монеты и счёта.
    let second = on_bingx(&core, Step::Selling);
    super::ledger::save(&core, &second).await;
    // Сделка 1: покупка, вывод отклонён 100437 до отправки — восстановление Spot/Funding (executor.rs).
    let mut first = on_bingx(&core, Step::Transfer);
    first.withdrawal_balance_before = Some(before());
    super::ledger::save(&core, &first).await;
    let id = first.id.clone();
    super::withdraw_recovery::start(&core, first, "вывод отклонён площадкой (100437)").await;
    // Автопроверка без настроек повторов: одна проверка, затем карточка видна человеку.
    let mut seen = None;
    for _ in 0..200 {
        seen = recovery_alert(&core, &id);
        if seen.as_ref().is_some_and(|s| s.1) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let (alert, announced, moved) = seen.expect("сделка 1 — в восстановлении Spot/Funding");
    assert!(announced, "карточка показана человеку");
    assert!(!moved, "перевода Funding → Spot не было");
    for auto in [true, false] {
        let r = super::withdraw_recovery::check(&core, &alert, auto).await;
        assert!(
            r.is_err(),
            "при второй сделке на счёте — без перевода и продажи: {r:?}"
        );
    }
    for ret in [false, true] {
        let sold = super::manual::sell_now(&core, &alert, ret).await;
        assert!(
            sold.is_err(),
            "кнопка не продаёт монеты второй сделки: {sold:?}"
        );
    }
    let c = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!((c.step, c.qty), (Step::WaitingHuman, dec(QTY)));
    assert!(c.transfers.is_empty(), "переводов нет");
    let (_, _, moved) = recovery_alert(&core, &id).expect("карточка осталась");
    assert!(!moved, "перевода Funding → Spot не было и после кнопок");
    let s = lk(&core.inner.deals).get(&second.id).cloned().unwrap();
    assert_eq!(
        (s.step, s.qty),
        (Step::Selling, dec(QTY)),
        "сделка 2 не тронута"
    );
}
