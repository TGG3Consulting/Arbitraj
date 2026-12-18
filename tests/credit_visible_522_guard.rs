//! Файл: tests/credit_visible_522_guard.rs
//! Что делает: сторож решения 522 «без настройки transfer.credit_visible_wait_ms — как раньше» на записанных данных:
//! - WKC → MEXC 18.11 (tests/data/wkc_mexc_2026-11-18): credit_visible::gate без настройки возвращает те же факт и учёт
//!   других, сделка (serde) и журнал не меняются — и при факте ниже записи (депозит «не виден»), и при видимом;
//!   apply_with после gate даёт то же, что без gate;
//! - значение настройки на системе каталог не принимает (область только площадка), путь тот же;
//! - MCRT → HTX 12.12 (tests/data/mcrt_htx_2026-12-12, стенд с настоящим адаптером HTX): reconcile_as без настройки на
//!   пыли — одно чтение баланса, без строк решения 522 и без сторожа после предела.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/t198_common, tests/credit_visible_522_live.

mod credit_visible_522_live;
mod t198_common;

use arb::core::Core;
use arb::core::credit_alert::Unread;
use arb::core::credit_visible::gate;
use arb::core::deal::Deal;
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use t198_common::{credited, j, journal, start};

/// Число строк журнала.
async fn count(core: &Core) -> usize {
    core.inner
        .deps
        .journal
        .list(100_000, None)
        .await
        .unwrap()
        .len()
}

/// gate без ожидания: вход = выход, сделка и журнал не тронуты; apply_with после gate = apply_with без него.
async fn same(core: &Core, a: &Deal, fact: Decimal) {
    // Фоновые записи прошлых шагов (учёт, журнал) — до замера.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let mut x = a.clone();
    let before = serde_json::to_string(&x).unwrap();
    let o = arb::core::remain_others::on_account(core, &x, &x.at);
    let n = count(core).await;
    let got = gate(core, &mut x, fact, o.clone(), Unread::Stuck).await;
    assert_eq!(got, Some((fact, o.clone())));
    assert_eq!(
        serde_json::to_string(&x).unwrap(),
        before,
        "сделка не тронута"
    );
    assert_eq!(count(core).await, n, "журнал не тронут");
    let (mut p, mut q) = (a.clone(), a.clone());
    let (g, o2) = got.unwrap();
    let r1 = arb::core::remain_fact::apply_with(core, &mut p, g, o2).await;
    let r2 = arb::core::remain_fact::apply_with(core, &mut q, fact, o).await;
    assert_eq!(r1, r2);
    let pick = |d: &Deal| {
        let c = d.credit.as_deref().unwrap();
        format!("{:?}", (d.step, d.qty, c.share, c.basis, c.rest))
    };
    assert_eq!(pick(&p), pick(&q));
}

#[tokio::test]
async fn wkc_without_setting_is_unchanged() {
    let core = start("g522-wkc").await;
    let w = journal();
    let r1 = j(&w, "/deals/0/deposit_record");
    let a = credited("20261118213557076WKC", "mexc", r1);
    arb::core::ledger::save(&core, &a).await;
    same(&core, &a, r1 * t198_common::d("0.98")).await;
    same(&core, &a, t198_common::d("1")).await;
    // Решение 522 (В4): значение системы каталог не принимает (область только площадка) — ожидания везде не будет.
    let v = Some(serde_json::json!(60000));
    let s = &core.inner.deps.settings;
    let r = s.set("transfer.credit_visible_wait_ms", Scope::Global, v, "тест");
    assert!(r.await.is_err());
    same(&core, &a, t198_common::d("1")).await;
}

#[test]
fn mcrt_without_setting_reads_once() {
    credit_visible_522_live::big(async {
        let d = credit_visible_522_live::dir("g522-mcrt");
        let (core, stand) = credit_visible_522_live::start(&d, 701, vec![]).await;
        let mut x = credit_visible_522_live::deal("G1");
        arb::core::ledger::save(&core, &x).await;
        arb::core::remain_fact::reconcile_as(&core, &mut x, Unread::Stuck).await;
        assert_eq!(stand.hits.lock().unwrap().len(), 1, "одно чтение");
        assert!(!credit_visible_522_live::noted(&x, "решение 522"));
        assert!(!arb::core::credit_visible_watch::armed("G1"), "сторожа нет");
    });
}
