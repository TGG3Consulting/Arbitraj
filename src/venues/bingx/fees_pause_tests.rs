//! Файл: venues/bingx/fees_pause_tests.rs
//! Что делает: решения 204, 496, 684 — срок паузы по текстам 100410. Тексты записаны: журнал бота 06.11.2026,
//! 04.12.2026 (tests/data/bsc_queue_incident_2026-12-04) и 26.12.2026 (tests/data/bingx_100410_2026-12-26 — текст из
//! журнала бота, тело ответа целиком не записано). «Сейчас» подставляется явно; Retry-After вживую не записан — его
//! значения здесь проверяют механизм.
//! Кто вызывает: cargo test --lib. От чего зависит: fees_pause.rs. Настройки: нет.

use super::*;

const OLD: &str =
    include_str!("../../../tests/data/bsc_queue_incident_2026-12-04/bingx_100410.jsonl");
const NEW: &str = include_str!("../../../tests/data/bingx_100410_2026-12-26/journal.jsonl");

/// Запись по id: (текст, момент записи в журнал, unix мс).
fn row(file: &str, id: u64) -> (String, i64) {
    let r = file
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|r| r["id"] == id)
        .unwrap();
    let at = chrono::DateTime::parse_from_rfc3339(r["at"].as_str().unwrap()).unwrap();
    let text = r["message"].as_str().unwrap().to_string();
    (text, at.timestamp_millis())
}

fn ms(msg: &str, header: Option<u64>, now: i64) -> Option<u64> {
    term(msg, header, now).map(|t| t.ms)
}

/// Прежний текст: срок — ровно до метки; без метки — паузы нет.
#[test]
fn recorded_old_texts() {
    let (m, at) = row(OLD, 26_428_040);
    assert_eq!(ms(&m, None, at), Some((1_796_424_333_501 - at) as u64));
    let (m, at) = row(OLD, 26_546_103);
    assert_eq!(ms(&m, None, at), Some((1_796_425_030_227 - at) as u64));
    let (m, at) = row(OLD, 26_462_316);
    assert_eq!(term(&m, None, at), None, "«rate limited» — срока нет");
    let m = "BingX, код 100410: code:100410:The endpoint trigger frequency limit rule is currently in the \
             disabled period and will be unblocked after 1793995854885";
    assert_eq!(ms(m, None, 1_793_995_854_885 - 60_000), Some(60_000));
}

/// Новый текст: метка и «(in Ns)» — берётся больший срок (вывод: 299,905 с и 300 с; баланс: 231,013 с и 234 с).
#[test]
fn recorded_new_texts() {
    let (m, at) = row(NEW, 1);
    assert_eq!(1_798_279_008_027 - at, 299_905);
    assert_eq!(ms(&m, None, at), Some(300_000));
    let (m, at) = row(NEW, 2);
    assert_eq!(1_798_278_457_430 - at, 231_013);
    assert_eq!(ms(&m, None, at), Some(234_000));
    // Часы бота отстают на 3 с: до метки дольше, чем «(in Ns)», — берётся метка.
    let (m, at) = row(NEW, 1);
    let t = term(&m, None, at - 3_000).unwrap();
    assert_eq!((t.ms, t.from), (302_905, "метка в тексте"));
}

/// Негодная метка (в прошлом или дальше предела): «(in Ns)», затем Retry-After, затем 300 с — только для далёкой.
#[test]
fn bad_mark_falls_back() {
    let (new, at) = row(NEW, 1);
    let (old, old_at) = row(OLD, 26_428_040);
    for shift in [3_600_000, -3_600_000] {
        let t = term(&new, Some(7), at + shift).unwrap();
        assert_eq!((t.ms, t.from), (300_000, "«(in Ns)» в тексте"));
        assert_eq!(ms(&old, Some(7), old_at + shift), Some(7_000));
    }
    assert_eq!(ms(&old, None, old_at + 3_600_000), None, "в прошлом");
    assert_eq!(ms(&old, None, old_at - 3_600_000), Some(300_000), "далеко");
    // Граница: ровно 305 с до метки — принята, на 1 мс дальше — нет.
    let edge = 1_796_424_333_501 - 305_000;
    assert_eq!(ms(&old, None, edge), Some(305_000));
    assert_eq!(ms(&old, None, edge - 1), Some(300_000));
}

/// Любой источник — не дольше 305 с: Retry-After с эпохой вместо секунд, такое же число в «(in Ns)», метка не по размеру.
#[test]
fn every_source_is_capped() {
    let (none, at) = row(OLD, 26_462_316);
    let t = term(&none, Some(1_797_415_006), at).unwrap();
    assert_eq!((t.ms, t.from), (305_000, "Retry-After"));
    assert_eq!(ms(&none, Some(u64::MAX), at), Some(305_000));
    assert_eq!(
        ms(&none, Some(1), at),
        Some(1_000),
        "нет метки, есть заголовок"
    );
    assert_eq!(ms(&none, Some(0), at), None);
    let (new, at) = row(NEW, 1);
    let huge = new.replace("(in 300s)", "(in 99999999999999999999999s)");
    assert_eq!(ms(&huge, None, at), Some(305_000));
    let long = new.replace("1798279008027 (in 300s)", "99999999999999999999999");
    assert_eq!(ms(&long, None, at), Some(300_000));
}

/// Документация (error-codes.md, примеры ответов, не живые): вид без метки — паузы нет; 109429 метки не даёт; число с
/// незнакомым ключом замечается.
#[test]
fn documented_texts() {
    let now = 1_797_415_006_153 - 179_000;
    let doc = "Rate limit exceeded. Please retry after 1797415006153 (in 179s).";
    assert_eq!(ms(doc, None, now), Some(179_000));
    let instant = "Too many requests, please retry later";
    assert_eq!(term(instant, None, now), None);
    assert!(!unknown_mark(instant) && !unknown_mark(doc));
    let other = "over 10 error code:109425 requests within 900000 ms for this api, please verify and fix it ,can \
                 retry after time: 1797414833501";
    assert_eq!(term(other, None, now), None);
    assert!(unknown_mark(other));
}
