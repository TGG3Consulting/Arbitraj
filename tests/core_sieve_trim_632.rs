//! Файл: tests/core_sieve_trim_632.rs
//! Что проверяет: решение 632 (core/sieve_trim.rs) — порядок включения отсева без пустых пулов V3:
//! - size.bound_mode не задана или record — не отсекает никогда, даже при достаточной записи;
//! - search — только при sieve.audit_share > 0, достаточных тесных сверках, живой сверке именно с исключёнными пулами
//!   (live_empty; live_checked мало) и без нарушений;
//! - запись — у доли кандидатов, свой накопитель; empty_applied поднимает только настоящий отсев;
//! - запись: отсёк бы — empty_cut, при принятом расчётом — ещё empty_cut_accepted; отсёк и прежний отсев — ничего.
//!
//! Счётчики и вид пула «t632» задаёт тест (проверка механизма). Кто вызывает: cargo test.
//! От чего зависит: arb::core::{sieve, sieve_trim, size_bound_rec}, tests/sieve_common.

mod sieve_common;
mod size_common;

use arb::core::sieve::Sieve;
use std::sync::Mutex;

use arb::core::sieve_audit::turn;
use arb::core::sieve_trim::{allowed, applied, tally};
use arb::core::size_bound_rec::{LIVE_EMPTY, WAYS, add, snapshot};
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sieve_common::{Way, dir};

const KIND: &str = "t632";

#[tokio::test]
async fn cuts_only_in_search_with_a_clean_record() {
    let path = std::env::temp_dir().join(format!("arb_trim_632_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let core = sieve_common::core(&path).await;
    let s = core.inner.deps.settings.clone();
    let set = |name: &'static str, v: Value| {
        let s = s.clone();
        async move { s.set(name, Scope::Global, Some(v), "тест").await.unwrap() }
    };
    let (d, way) = (dir(Way::DexCex), WAYS[1]);
    let key = format!("{way} {KIND}");
    let cuts = || allowed(&s, &d, way, &[KIND]);
    set("size.bound_min_tight", json!(3)).await;
    set("sieve.audit_share", json!("0.1")).await;
    add(&key, "tight", 3);
    add(&key, "live_checked", 1);
    assert!(!cuts(), "режим не задан");
    set("size.bound_mode", json!("record")).await;
    assert!(!cuts(), "record только считает");
    set("size.bound_mode", json!("search")).await;
    assert!(!cuts(), "live_checked не доказывает верх без пустых пулов");
    add(&key, LIVE_EMPTY, 1);
    assert!(cuts(), "search, запись достаточна");
    assert!(!allowed(&s, &d, way, &["t632-new"]), "вид пула без сверок");
    set("size.bound_min_tight", json!(4)).await;
    assert!(!cuts(), "сверок мало");
    set("size.bound_min_tight", json!(3)).await;
    set("sieve.audit_share", json!("0")).await;
    assert!(!cuts(), "живого контроля нет");
    set("sieve.audit_share", json!("0.1")).await;
    assert!(cuts());
    add(&key, "violation", 1);
    assert!(!cuts(), "верх ошибся");
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn record_counts_what_would_be_cut() {
    let cut = Sieve::Cut {
        reason: "граница".into(),
        data: json!({}),
    };
    let na = Sieve::Na {
        class: "overflow",
        why: "верх пула не помещается в число".into(),
    };
    for was in [&na, &Sieve::Pass] {
        assert_eq!(tally(was, &Sieve::Pass, true), ["empty_seen"]);
        assert_eq!(tally(was, &cut, false), ["empty_seen", "empty_cut"]);
        let all = ["empty_seen", "empty_cut", "empty_cut_accepted"];
        assert_eq!(tally(was, &cut, true), all);
    }
    assert!(tally(&cut, &cut, true).is_empty());
}

#[test]
fn record_checks_only_its_share() {
    let (mine, other) = (Mutex::new(Decimal::ZERO), Mutex::new(Decimal::ZERO));
    let share = Decimal::new(1, 1);
    let picked = (0..100).filter(|_| turn(&mine, share)).count();
    assert_eq!(picked, 10);
    assert_eq!(*other.lock().unwrap(), Decimal::ZERO);
    assert!(
        (0..5).all(|_| turn(&other, Decimal::ONE)),
        "доля 1 — каждый"
    );
}

#[test]
fn only_a_real_cut_counts_as_applied() {
    let n = || snapshot().get("empty_applied").copied().unwrap_or_default();
    let cut = |data: Value| Sieve::Cut {
        reason: "граница".into(),
        data,
    };
    let was = n();
    applied(&cut(json!({ "by": "usd" })));
    applied(&Sieve::Pass);
    tally(
        &Sieve::Pass,
        &cut(json!({ "empty_pools": "исключены" })),
        true,
    );
    assert_eq!(n(), was);
    applied(&cut(json!({ "empty_pools": "исключены" })));
    assert_eq!(n(), was + 1);
}
