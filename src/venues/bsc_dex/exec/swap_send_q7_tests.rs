//! Тест решения 497 Q7 на ЗАПИСИ base_dex id 26544894 (tests/data/bsc_queue_incident_2026-12-04/core_op_errors.jsonl,
//! вырезка crash1/journal.jsonl): разрешение продажи «не прошло: NotIncluded» с хешем отмены в tx. Сборка 238606c5
//! записала код SwapReverted; по Q7 код — TxNotIncluded, и ядро видит подтверждённую отмену (повтор по решению 229).

use super::approve_fail_code;
use crate::core::types::TxOutcome;
use crate::gateway::errors::{ErrorCode, GatewayError};

#[test]
fn recorded_approve_not_included_is_cancel_confirmed() {
    let text =
        include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/core_op_errors.jsonl");
    let row = text
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|r| r["id"] == 26544894)
        .unwrap();
    let data: serde_json::Value = serde_json::from_str(row["data"].as_str().unwrap()).unwrap();
    let mut e: GatewayError = serde_json::from_value(data["error"].clone()).unwrap();
    let outcome = e.tx.as_ref().unwrap().outcome;
    assert_eq!(outcome, TxOutcome::NotIncluded);
    assert_eq!(
        e.code,
        ErrorCode::SwapReverted,
        "так записала прежняя сборка"
    );
    e.code = approve_fail_code(outcome);
    assert!(crate::core::op_error::OpError::from(&e).cancel_confirmed());
    assert_eq!(
        approve_fail_code(TxOutcome::Reverted),
        ErrorCode::SwapReverted
    );
}
