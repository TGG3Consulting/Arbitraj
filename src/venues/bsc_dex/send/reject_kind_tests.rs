//! Тесты reject_kind.rs (spec-K-v8 К-8) на ЗАПИСАННЫХ отказах каналов:
//! tests/data/bsc_queue_incident_2026-12-04/channel_rejects.jsonl — 11 записей send.channel_rejected из crash1/journal.jsonl
//! и crash2/journal_before.jsonl. Текст ошибки канала — часть записи между «<канал>: » и «; транзакция» /
//! «; первая транзакция» (так её собирает send/reject_log.rs). Поломка (Failing) — только у HTTP 502 (26403226) и
//! таймаута (26470048); остальные — отказ по правилам канала.

use super::{RejectKind, kind};

const DATA: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/channel_rejects.jsonl");

/// Текст ошибки канала из записи журнала.
fn error_text(message: &str) -> &str {
    let tail = message.split_once(": ").map(|(_, t)| t).unwrap_or(message);
    let end = tail
        .find("; первая транзакция")
        .or_else(|| tail.find("; транзакция"))
        .unwrap_or(tail.len());
    &tail[..end]
}

#[test]
fn recorded_rejects_split_into_rule_and_broken() {
    let mut seen = 0;
    for line in DATA.lines().filter(|l| !l.trim().is_empty()) {
        let v: serde_json::Value = serde_json::from_str(line).expect("строка фикстуры — JSON");
        let id = v["id"].as_u64().expect("id");
        let k = kind(error_text(v["message"].as_str().expect("message")));
        let broken = matches!(id, 26403226 | 26470048);
        if broken {
            assert_eq!(k, RejectKind::Broken, "id {id}");
        } else {
            assert!(matches!(k, RejectKind::Rule(_)), "id {id}: {k:?}");
        }
        seen += 1;
    }
    assert_eq!(seen, 11);
}

/// spec-K К-7: записанный ответ JetBuilder (журнал инцидента 04.12, id 26374276) — «уже есть в канале», не отказ.
#[test]
fn recorded_from_mempool_is_already_in_channel() {
    let msg = "JetBuilder, код -38000: all txs in the bundle are from mempool";
    assert!(super::already_in_channel(msg));
    assert!(!super::already_in_channel(
        "JetBuilder, код -38000: nonce too low"
    ));
}
