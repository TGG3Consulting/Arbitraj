//! Файл: tests/core_sieve_trim_632.rs
//! Что проверяет: решение 632 (core/sieve_trim.rs) — порядок включения отсева без пустых пулов V3:
//! - size.bound_mode не задана или record — не отсекает никогда, даже при достаточной записи;
//! - search — только при sieve.audit_share > 0, достаточных тесных сверках, сверенном живом отсеве и без нарушений;
//! - запись: отсёк бы — empty_cut, при принятом расчётом — ещё empty_cut_accepted; отсёк и прежний отсев — ничего.
//!
//! Счётчики и вид пула «t632» задаёт тест (проверка механизма). Кто вызывает: cargo test.
//! От чего зависит: arb::core::{sieve, sieve_trim, size_bound_rec}, tests/sieve_common.

mod sieve_common;
mod size_common;

use arb::core::sieve::Sieve;
use arb::core::sieve_trim::{allowed, tally};
use arb::core::size_bound_rec::{WAYS, add};
use arb::settings::value::Scope;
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
