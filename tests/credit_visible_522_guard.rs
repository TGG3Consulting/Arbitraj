//! Файл: tests/credit_visible_522_guard.rs
//! Что делает: сторож решения 522 «без настройки transfer.credit_visible_wait_ms — как раньше» на записанных данных:
//! - WKC → MEXC 18.11 (tests/data/wkc_mexc_2026-11-18): одна ждущая на счёте, ждать нельзя (настройки нет) — решение по
//!   очереди (credit_queue::split_for, решение 660) тождественно распределению решения 413 — и при факте ниже записи
//!   (депозит «не виден»), и при видимом; сделка подтверждается этой же долей;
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
use arb::core::credit_apply::input;
use arb::core::credit_queue::split_for;
use arb::core::credit_split::split;
use arb::core::deal::Deal;
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use t198_common::{credited, j, journal, start};

/// Одна ждущая, ждать нельзя: очередь = распределение решения 413, доля сделки — оно же.
async fn same(core: &Core, a: &Deal, fact: Decimal) {
    let o = arb::core::remain_others::on_account(core, a, &a.at);
    let was = split(&input(core, a, fact, &o));
    assert_eq!(split_for(core, a, fact, &o, true).as_ref(), Some(&was));
    let mut p = a.clone();
    assert!(arb::core::remain_fact::apply_fact(core, &mut p, fact).await);
    let c = p.credit.as_deref().unwrap();
    assert_eq!(c.share, was.share_of(&a.id));
    assert_eq!((c.rest, p.qty, p.step), (None, c.share.unwrap(), a.step));
    // Учёт памяти — снова «ждёт доли» для следующей проверки.
    arb::core::ledger::save(core, a).await;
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
