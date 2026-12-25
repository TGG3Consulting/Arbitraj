//! Файл: tests/credit_recover_660.rs
//! Что делает: решение 660 — ожидание и дорешение на числах инцидента GTAI 24.12.2026 (tests/data/gtai_gate_2026-12-24).
//! Записи, прежние доли и балансы — из журнала; путь — настоящее ядро и стенд (tests/live_660_common). Моменты, когда
//! депозит становится виден, — проверка механизма.
//! - три зачисления подряд при исправленном ожидании — каждой своя запись, прежний остаток счёта цел;
//! - живое состояние после инцидента (С1 ждёт доли в «Ручном управлении», С3 с остатком, С2 остановлена) круг сверки
//!   дорешает сам: 4505, 3269 и 34.04172, без человека;
//! - K4 перезапуск во время ожидания — доля решена, сделка остановлена, уведомление deal.credit_visible;
//! - остановленная сделка не держит круг сверки, пока на счёте идёт чужая продажа;
//! - K14 доля решена совместно, копия в алерте прежняя — возврат по памяти.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/gtai_660_common, tests/live_660_common, tests/t198_common, tests/t198_live.

mod gtai_660_common;
mod live_660_common;
mod t198_common;
mod t198_live;

use std::time::Duration;

use arb::core::credit_fact::{Basis, confirm, pending, rest};
use arb::core::deal::Step;
use arb::core::types::VenueId;
use gtai_660_common::{deal, decided_early, n};
use live_660_common::{T, V, alert, alert_of, live, logged, mem, one, round, share};
use t198_common::d;
use t198_live::big;

#[test]
fn three_parallel_credits_get_their_own_records() {
    let _one = one();
    big(async {
        let old = n("/outsider");
        let (core, stand) = live("sim-660", &old.to_string(), 20_000).await;
        let list = [deal(0, V, T), deal(1, V, T), deal(2, V, T)];
        let mut total = old;
        let mut tasks = Vec::new();
        for x in &list {
            arb::core::ledger::save(&core, x).await;
            let (c, mut y) = (core.clone(), x.clone());
            tasks.push(tokio::spawn(async move {
                arb::core::remain_fact::reconcile(&c, &mut y).await
            }));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        for (x, h) in list.iter().zip(tasks) {
            assert_eq!(share(&core, &x.id), None, "своих монет ещё не видно");
            total += x.qty;
            *stand.btc.lock().unwrap() = total.to_string();
            assert!(h.await.unwrap());
            assert_eq!(share(&core, &x.id), Some(x.qty));
            assert_eq!(rest(&mem(&core, &x.id)), None);
        }
        assert!(core.inner.alerts.lock().unwrap().is_empty(), "без человека");
    });
}

#[test]
fn incident_state_is_resolved_without_human() {
    let _one = one();
    big(async {
        let fact = n("/later_balance/free");
        let (core, _) = live("state-660", &fact.to_string(), 20_000).await;
        let mut b = decided_early(1, V, T);
        b.step = Step::Halted;
        arb::core::ledger::save(&core, &b).await;
        let a = deal(0, V, T);
        alert(&core, &a, None).await;
        let c = decided_early(2, V, T);
        alert(&core, &c, None).await;
        let v = VenueId(V.into());
        round(&core).await;
        assert!(pending(&mem(&core, &a.id)), "первая встреча — ничего");
        for _ in 0..60 {
            // Порядок кругов — как в reconcile.rs.
            round(&core).await;
            arb::core::credit_rest_park::round(&core, &v).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            if share(&core, &c.id) == Some(d("3269")) && alert_of(&core, &c.id).is_none() {
                break;
            }
        }
        assert_eq!(share(&core, &a.id), Some(d("4505")));
        assert_eq!(share(&core, &c.id), Some(d("3269")));
        assert_eq!(share(&core, &b.id), Some(d("34.04172")));
        for x in [&a, &b, &c] {
            assert_eq!(rest(&mem(&core, &x.id)), None);
        }
        assert!(logged(&core, "core.credit_fact", "возвращена в работу").await >= 2);
    });
}

/// K4: перезапуск во время ожидания остановил сделку, она ждёт доли.
#[test]
fn halted_deal_is_decided_and_reported() {
    let _one = one();
    big(async {
        let (core, stand) = live("k4-660", "0.63134", 20_000).await;
        let mut a = deal(0, V, T);
        a.step = Step::Halted;
        arb::core::ledger::save(&core, &a).await;
        for _ in 0..3 {
            round(&core).await;
        }
        assert!(pending(&mem(&core, &a.id)), "депозита не видно — ждём");
        *stand.btc.lock().unwrap() = n("/deals/1/on_account").to_string();
        round(&core).await;
        let m = mem(&core, &a.id);
        assert_eq!((m.step, m.qty), (Step::Halted, d("4505")));
        assert_eq!(share(&core, &a.id), Some(d("4505")));
        assert_eq!(logged(&core, "deal.credit_visible", "дорешена").await, 1);
    });
}

/// На счёте продаётся другая сделка (замок счёта занят): круг сверки не стоит, доля решается после продажи.
#[test]
fn halted_deal_does_not_hold_round_during_sale() {
    let _one = one();
    big(async {
        let fact = n("/deals/1/on_account").to_string();
        let (core, _) = live("k4-sale-660", &fact, 20_000).await;
        let mut a = deal(0, V, T);
        a.step = Step::Halted;
        arb::core::ledger::save(&core, &a).await;
        let sale = arb::core::credit_lock::sale(&a.at, a.held_asset()).await;
        for _ in 0..3 {
            let r = tokio::time::timeout(Duration::from_secs(5), round(&core)).await;
            assert!(r.is_ok(), "круг ждёт чужую продажу");
        }
        assert!(pending(&mem(&core, &a.id)));
        drop(sale);
        round(&core).await;
        assert_eq!(share(&core, &a.id), Some(d("4505")));
    });
}

/// K14: остаток третьей решён совместно (3269), копия в алерте прежняя — вторая встреча возвращает сделку по памяти.
#[test]
fn stale_alert_returns_deal_from_memory() {
    let _one = one();
    big(async {
        let fact = n("/deals/2/record") + n("/outsider");
        let (core, _) = live("k14-660", &fact.to_string(), 20_000).await;
        let c = decided_early(2, V, T);
        alert(&core, &c, None).await;
        let mut m = mem(&core, &c.id);
        confirm(&mut m, n("/deals/2/record"), Basis::Balance);
        arb::core::ledger::save(&core, &m).await;
        round(&core).await;
        assert!(alert_of(&core, &c.id).is_some(), "первая встреча");
        round(&core).await;
        assert!(logged(&core, "core.credit_fact", "решён совместно").await >= 1);
        assert_eq!(share(&core, &c.id), Some(d("3269")));
    });
}
