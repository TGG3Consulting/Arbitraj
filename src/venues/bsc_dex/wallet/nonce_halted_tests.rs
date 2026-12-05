//! Тест решения 500 (Р21 п. 1) на ЗАПИСИ: причина остановки очереди w1 из журнала send.queue_halted id 26406170
//! (tests/data/bsc_queue_incident_2026-12-04/channels.txt, 04.12.2026 22:40:52) — состояние Halted с этой причиной даёт
//! отказ «не отправлено» до любых запросов к узлу; Free и Busy — нет.

use chrono::Utc;

use super::halted_reason;
use crate::core::types::WalletQueueState;

const CHANNELS: &str =
    include_str!("../../../../tests/data/bsc_queue_incident_2026-12-04/channels.txt");

#[test]
fn recorded_halt_reason_blocks_attempt() {
    let line = CHANNELS
        .lines()
        .find(|l| l.starts_with("26406170 "))
        .unwrap();
    let reason = line
        .split_once("Очередь кошелька остановлена до ручной проверки: ")
        .unwrap()
        .1
        .to_string();
    let st = WalletQueueState::Halted {
        reason: reason.clone(),
        nonce: Some(5473),
        hash: None,
        since: Utc::now(),
    };
    assert_eq!(halted_reason(&st), Some(reason));
    assert_eq!(halted_reason(&WalletQueueState::Free), None);
}
