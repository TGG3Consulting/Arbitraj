//! Решение 585 ч. 4 (суд 23.12): зачёт исполнения ордера Permit2 по переводам кошелька — на записанной выплате
//! Permit2-ордера PancakeSwap X в Base (tests/data/first_run_dex_2026-11-26/pancakex_base_history.json.gz: квитанция,
//! поля paid / received записи). Ордер Tristero — тот же Permit2 PermitWitnessTransferFrom: вход уходит из кошелька
//! филлеру, выход приходит кошельку. Плюс таблица вердикта. Моков нет.
use super::settle::{Verdict, credited, moves, verdict};
use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256, U256};
use flate2::read::GzDecoder;
use serde_json::Value;

#[test]
fn permit2_fill_is_credited_from_recorded_receipt() {
    let d: Value = serde_json::from_reader(GzDecoder::new(
        &include_bytes!("../../../../tests/data/first_run_dex_2026-11-26/pancakex_base_history.json.gz")[..],
    ))
    .unwrap();
    for h in d["history"].as_array().unwrap() {
        let a = |v: &Value| v.as_str().unwrap().parse::<Address>().unwrap();
        let n = |v: &Value| v.as_str().unwrap().parse::<U256>().unwrap();
        let logs: Vec<Log> = serde_json::from_value(h["receipt"]["logs"].clone()).unwrap();
        let owner = a(&h["order"]["offerer"]);
        let (src, dst) = (a(&h["paid"]["token"]), a(&h["received"]["token"]));
        let out = moves(&logs, src, owner, true);
        let inn = moves(&logs, dst, owner, false);
        let (tx, got) = credited(&out, &inn, n(&h["paid"]["amount"]), a(&h["order"]["filler"])).unwrap();
        assert_eq!(tx, h["receipt"]["transactionHash"].as_str().unwrap().parse::<B256>().unwrap());
        assert_eq!(got, n(&h["received"]["amount"]));
        let min = n(&h["order"]["outputs"][0]["endAmount"]);
        assert_eq!(verdict(false, false, Some((tx, got)), min), Verdict::Filled(tx, got));
        assert!(matches!(verdict(true, true, Some((tx, got)), min), Verdict::Conflict(_)));
        assert!(credited(&out, &inn, n(&h["paid"]["amount"]) + U256::ONE, Address::ZERO).is_none());
    }
    assert_eq!(verdict(true, true, None, U256::ONE), Verdict::NotFilled);
    assert_eq!(verdict(true, false, None, U256::ONE), Verdict::Wait);
    assert!(matches!(verdict(false, true, None, U256::ONE), Verdict::Conflict(_)));
}
