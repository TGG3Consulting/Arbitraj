//! Тест sell_fresh.rs (решение 497 Q4) на ЗАПИСИ утра ETH: tests/data/bsc_queue_incident_2026-12-04/
//! eth_morning_refusals.jsonl — 12 записей core.op_error сделки 20261204070008581ETH (crash2/journal_before.jsonl,
//! 07:00:19.483–07:00:23.865, id 24530251 …). Граница (худшая цена ордера) из текста каждой записи. Было: 12 ордеров
//! (11 повторов сгорело). После Q4: ордер с этой границей уходит один раз, остальные — ожидание новой котировки.

use rust_decimal::Decimal;
use std::str::FromStr;

use super::should_send;

const DATA: &str =
    include_str!("../../tests/data/bsc_queue_incident_2026-12-04/eth_morning_refusals.jsonl");

/// Граница сделки из текста «… дешевле границы сделки <число> (худшая цена плана ядра) …».
fn boundary(msg: &str) -> Decimal {
    let tail = msg.split("границы сделки ").nth(1).unwrap();
    Decimal::from_str(tail.split_whitespace().next().unwrap()).unwrap()
}

#[test]
fn recorded_eth_morning_sends_once_with_same_boundary() {
    let mut refused = None;
    let mut sent = 0;
    for line in DATA.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let w = boundary(v["message"].as_str().unwrap());
        if should_send(refused, w) {
            sent += 1;
            // Ордер отказан предпроверкой — цена запоминается (sell.rs).
            refused = Some(w);
        }
    }
    assert_eq!(DATA.lines().count(), 12);
    assert_eq!(sent, 1);
}
