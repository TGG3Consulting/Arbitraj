//! Файл: tests/core_risk_count_q6.rs
//! Что делает: решение 497 Q6 (меняет решение 177) на ЗАПИСАННЫХ ошибках шлюза
//! (tests/data/bsc_queue_incident_2026-12-04/core_op_errors.jsonl, вырезка crash1/journal.jsonl):
//! TxNotIncluded продажи EDEN (id 26463282) и бандла RLS (id 26465278) в «ошибки площадки подряд» не входят;
//! неясный исход EDEN (id 26406173, OutcomeUnknown) — тоже; ошибка с транзакцией иного кода — входит: запись
//! 26441904 (approve покупки, код SwapReverted с фактом транзакции — так её записала сборка 238606c5).
//! Кто вызывает: cargo test. От чего зависит: arb::core::risk_count::counts.

use arb::gateway::errors::GatewayError;

/// Ошибка шлюза из записи журнала по id.
fn err(id: u64) -> GatewayError {
    let text = include_str!("data/bsc_queue_incident_2026-12-04/core_op_errors.jsonl");
    let row = text
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|r| r["id"] == id)
        .unwrap();
    let data: serde_json::Value = serde_json::from_str(row["data"].as_str().unwrap()).unwrap();
    serde_json::from_value(data["error"].clone()).unwrap()
}

#[test]
fn not_included_and_unknown_do_not_count_in_row() {
    assert!(!arb::core::risk_count::counts(&err(26463282)));
    assert!(!arb::core::risk_count::counts(&err(26465278)));
    assert!(!arb::core::risk_count::counts(&err(26406173)));
}

#[test]
fn other_error_with_tx_still_counts() {
    let e = err(26441904);
    assert!(e.tx.is_some());
    assert!(arb::core::risk_count::counts(&e));
}
