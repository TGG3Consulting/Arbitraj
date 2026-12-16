//! Файл: tests/journal_shape_562.rs
//! Что проверяет: решение 562 — чистые функции:
//! (Т4а, З) core::reject_shape::changed: отказ паузы после 429 с разным отсчётом — одна запись на серию; «код 39995»,
//!   «нет поля amountEv», «пока не виден» — запись на каждую смену; по точному тексту смена одного числа не глотается;
//!   смена «пауза ↔ другая ошибка» — запись. Тексты — виды строк журнала бота за 15.12 22:29:58–22:31:30 (решение 562,
//!   разбор инцидента FLOKI); числа отсчёта — из того же журнала (9731, 9230 мс);
//! (Т6а, З) gateway::tx_hash::in_json: хеш живой записи депозита MEXC находится в видах «0x…», без «0x», с «:96»;
//!   чужой хеш, не-JSON, пустой хеш — нет (tests/data/mexc_2026-11-29/deposit_hisrec_usdc_base.json);
//! (Т5а, М) venues::phemex::deposit_page::fresh — шаг 500 мс (venue.status_poll_ms [phemex] на боте в момент
//!   инцидента), возраст и метки задаёт тест;
//! (Т3б, М) venues::phemex::rate_head::reset / shown — имена заголовков из документации Phemex (#rate-limits:
//!   x-ratelimit-retry-after-<groupName>, у others без окончания; x-ratelimit-remaining-*, x-ratelimit-capacity-*),
//!   значения задаёт тест (живого ответа 429 в репозитории нет — docs/TASKS.md 562-г).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::reject_shape, arb::gateway::tx_hash, arb::venues::phemex (deposit_page, rate_head).

use std::time::Duration;

use arb::core::reject_shape::changed;
use arb::gateway::tx_hash::in_json;
use arb::venues::phemex::deposit_page::fresh;
use arb::venues::phemex::rate_head::{Reset, reset, shown};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

#[test]
fn journal_by_shape_only_for_rate_limit() {
    // (текст, RateLimited?) в порядке инцидента.
    let lines = [
        ("Депозит 0xA пока не виден Phemex", false),
        ("Phemex: непонятный ответ: нет поля amountEv", false),
        (
            "Phemex: пауза после HTTP 429 — ещё 9731 мс запросы не отправляются",
            true,
        ),
        (
            "Phemex: пауза после HTTP 429 — ещё 9230 мс запросы не отправляются",
            true,
        ),
        (
            "Phemex, код 39995 (HTTP 429): Too many requests. — пауза 10000 мс (venue.rate_limit_pause_ms)",
            true,
        ),
        (
            "Phemex: пауза после HTTP 429 — ещё 9000 мс запросы не отправляются",
            true,
        ),
        ("Phemex: непонятный ответ: нет поля amountEv", false),
        ("Phemex: непонятный ответ: нет поля amountEv", false),
    ];
    let mut last = String::new();
    let wrote: Vec<bool> = lines
        .iter()
        .map(|(t, rl)| changed(&mut last, t, *rl))
        .collect();
    assert_eq!(wrote, [true, true, true, false, true, true, true, false]);
    // По точному тексту смена числа — запись (статус 7 → 8).
    let mut last = String::new();
    assert!(changed(&mut last, "статус депозита 7", false));
    assert!(changed(&mut last, "статус депозита 8", false));
    assert!(!changed(&mut last, "статус депозита 8", false));
}

#[test]
fn hash_in_recorded_deposit() {
    let raw = std::fs::read_to_string("tests/data/mexc_2026-11-29/deposit_hisrec_usdc_base.json")
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let tx = v[0]["transHash"].as_str().unwrap();
    let bare = tx.trim_start_matches("0x");
    for h in [
        tx.to_string(),
        bare.to_string(),
        bare.to_uppercase(),
        format!("{tx}:96"),
    ] {
        assert!(in_json(&raw, &h), "{h}");
    }
    let other = format!("{}00", &tx[..tx.len() - 2]);
    assert!(!in_json(&raw, &other));
    assert!(!in_json("Phemex: непонятный ответ", tx), "не JSON");
    assert!(!in_json(&raw, ""), "пустой хеш");
    // Кусок хеша внутри другого значения — не совпадение (сравнение по значениям, не подстрокой).
    assert!(!in_json(&raw, &tx[..20]));
}

#[test]
fn page_fresh() {
    let t = Duration::from_millis(500);
    assert!(fresh(Duration::from_millis(499), t, 3, 3));
    assert!(
        !fresh(Duration::from_millis(500), t, 3, 3),
        "возраст = интервал — устарела"
    );
    assert!(
        !fresh(Duration::from_millis(10), t, 3, 4),
        "событие прихода после начала запроса"
    );
}

fn heads(list: &[(&'static str, &'static str)]) -> HeaderMap {
    let mut h = HeaderMap::new();
    for &(n, v) in list {
        h.insert(HeaderName::from_static(n), HeaderValue::from_static(v));
    }
    h
}

#[test]
fn rate_headers() {
    let h = heads(&[
        ("x-ratelimit-retry-after", "7"),
        ("x-ratelimit-retry-after-spotorder", "12"),
    ]);
    assert_eq!(
        reset(&h),
        Reset::Secs(
            12,
            "x-ratelimit-retry-after-spotorder=12; x-ratelimit-retry-after=7".into()
        )
    );
    for bad in ["0", "1.5", "abc"] {
        let h = heads(&[("x-ratelimit-retry-after", bad)]);
        assert_eq!(
            reset(&h),
            Reset::Unparsed(format!("x-ratelimit-retry-after={bad}"))
        );
    }
    assert_eq!(reset(&heads(&[("retry-after", "5")])), Reset::Absent);
    let h = heads(&[
        ("x-ratelimit-remaining", "97"),
        ("x-ratelimit-capacity", "100"),
        ("content-type", "application/json"),
    ]);
    assert_eq!(
        shown(&h).as_deref(),
        Some("x-ratelimit-capacity=100; x-ratelimit-remaining=97")
    );
    assert_eq!(shown(&heads(&[("content-type", "application/json")])), None);
}
