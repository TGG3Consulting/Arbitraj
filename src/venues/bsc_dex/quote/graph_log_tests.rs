//! Тест graph_log.rs (решение 497 Q9) на ЗАПИСАННЫХ строках журнала dex.router_graph:
//! tests/data/bsc_queue_incident_2026-12-04/router_graph.jsonl — первые 600 записей crash1/journal.jsonl вида
//! dex.router_graph с текстом не длиннее 600 символов (длинные пропущены только ради размера фикстуры), по порядку.
//! До Q9 записей было бы 600; после — по одной на смену причины монеты. Записей успеха графа в журнале нет, поэтому
//! восстановление проверяется только на том, что после него та же причина пишется снова.

use super::{failure_is_new, recovered};

const DATA: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/router_graph.jsonl");

#[test]
fn recorded_router_graph_written_once_per_reason() {
    let rows: Vec<serde_json::Value> = DATA
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 600);
    // Своя площадка теста, чтобы память не пересекалась с другими тестами процесса.
    let venue = |r: &serde_json::Value| format!("q9test-{}", r["venue"].as_str().unwrap());
    let written = rows
        .iter()
        .filter(|r| {
            failure_is_new(
                0,
                &venue(r),
                r["ticker"].as_str().unwrap_or(""),
                r["message"].as_str().unwrap(),
            )
        })
        .count();
    let mut keys: Vec<(String, String, String)> = rows
        .iter()
        .map(|r| {
            (
                venue(r),
                r["ticker"].as_str().unwrap_or("").to_string(),
                super::key_text(r["message"].as_str().unwrap()),
            )
        })
        .collect();
    keys.sort();
    keys.dedup();
    assert!(
        written <= keys.len(),
        "записано {written}, причин {}",
        keys.len()
    );
    assert!(written < 600);
    let first = &rows[0];
    let (v, a, m) = (
        venue(first),
        first["ticker"].as_str().unwrap_or("").to_string(),
        first["message"].as_str().unwrap(),
    );
    assert!(recovered(0, &v, &a));
    assert!(!recovered(0, &v, &a));
    assert!(failure_is_new(0, &v, &a, m));
}
