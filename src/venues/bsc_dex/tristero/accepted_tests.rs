//! Шлюз подписи Tristero: accepted.json равен записи роутера Arbitrum (tests/data/arbitrum_tristero_2026-12-23), до
//! приёмки подпись закрыта с причиной, после — только этому роутеру и только TAKER. Моков нет.
use super::{
    accepted::{ROWS, Row, open},
    fills_tests::{fills, json_file},
    wire::Quote,
};
use alloy_primitives::{B256, Bytes, keccak256};

#[test]
fn row_equals_the_recorded_router_and_its_verified_source() {
    let r = json_file("router.json");
    let row = ROWS.iter().find(|x| x.chain == r["chain"].as_u64().unwrap()).unwrap();
    let code: Bytes = r["code"].as_str().unwrap().parse().unwrap();
    assert_eq!(r["address"].as_str().unwrap().parse(), Ok(row.router));
    assert_eq!((keccak256(&code), r["sourcify"]["match"].as_str()), (row.code_keccak, Some("exact_match")));
    assert!(row.record.ends_with("arbitrum_tristero_2026-12-23"));
    assert!(fills().iter().any(|f| f.order.q.router == row.router && f.order.q.order_type == row.order_type));
}

#[test]
fn signing_is_closed_until_the_record_is_accepted() {
    assert!(ROWS.iter().all(|r| !r.accepted), "открывает только приёмка судьи");
    let set = |accepted: bool| -> Vec<Row> { ROWS.iter().cloned().map(|r| Row { accepted, ..r }).collect() };
    let why = open(&set(false), 42161).unwrap_err();
    assert!(why.starts_with("подпись закрыта") && why.contains("нет живой котировки и первого ордера владельца"), "{why}");
    assert!(open(&set(true), 8453).unwrap_err().contains("сети 8453"));
    let rows = set(true);
    let row = open(&rows, 42161).unwrap();
    for f in fills() {
        assert_eq!(row.allows(&f.order.q, row.code_keccak).is_ok(), f.order.q.order_type == "TAKER");
        assert!(row.allows(&f.order.q, B256::ZERO).is_err());
        // М5: разбор роутера — EXTERNAL и «монета = валюта» списываются без выплаты.
        let external = Quote { order_type: "EXTERNAL".into(), ..f.order.q.clone() };
        assert!(row.allows(&external, row.code_keccak).is_err());
        let same = Quote { dst: f.order.q.src, ..f.order.q.clone() };
        assert!(row.allows(&same, row.code_keccak).unwrap_err().contains("один токен"));
    }
}
