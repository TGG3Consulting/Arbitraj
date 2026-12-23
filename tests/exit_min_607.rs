//! Файл: tests/exit_min_607.rs
//! Что делает: решение 607 — откат пробы ПРОДАЖИ выхода по минимуму Universal Router узнаётся, когда узел кладёт селектор в
//! error.data (пере-замер решения 248 начинается); покупка, продажа входа и другой откат — прежние. Ответы узла —
//! tests/data/exit_min_607/revert.json (reth на BSC); прежний вид ответа (селектор в тексте) — журнал бота SMARS 10.11.
//! Исполнители v5–v7: пустой откат уже узнаёт решение 526. Сам пере-замер (порог, новый минимум) не менялся — здесь
//! проверяется только признак, по которому он начинается.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec::{ur_short, executor::remeasure_bare}, tests/buy_bound_common. Моков нет.

mod buy_bound_common;

use serde_json::{Value, json};

use arb::core::types::{Side, TradeRequest};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::exec::executor::{remeasure, remeasure_bare};
use arb::venues::bsc_dex::exec::ur_short::{exit_short, too_little};

use buy_bound_common::{bounded, read, req};

fn rows() -> Vec<(String, CallResult)> {
    let record = read("exit_min_607/revert.json");
    let one = |r: &Value| {
        let sim = serde_json::from_value(r["simulate"].clone()).unwrap();
        (r["case"].as_str().unwrap().to_string(), sim)
    };
    record["rows"].as_array().unwrap().iter().map(one).collect()
}

/// Запросы, при которых пере-замера нет: покупка и продажа входа (не выход).
fn others() -> [TradeRequest; 2] {
    let m = bounded();
    let mut entry = req(Side::Sell, &m);
    entry.exit_position = false;
    [req(Side::Buy, &m), entry]
}

#[test]
fn a_recorded_exit_revert_by_the_minimum_starts_the_remeasure() {
    let exit = req(Side::Sell, &bounded());
    let mut seen = 0;
    for (name, r) in rows() {
        let want = match name.as_str() {
            "Universal Router: минимум шага" => Some("V3TooLittleReceived"),
            "Universal Router: проверка баланса" => {
                Some("ExecutionFailed(BalanceTooLow)")
            }
            _ => None,
        };
        let text = r.error.as_ref().unwrap().message.clone();
        assert_eq!(
            too_little(&r.return_data, &text),
            None,
            "{name}: прежний разбор не видел"
        );
        let res = [r];
        assert_eq!(exit_short(&exit, &res), want, "{name}");
        assert!(
            others().iter().all(|x| exit_short(x, &res).is_none()),
            "{name}"
        );
        seen += 1;
    }
    assert_eq!(seen, 6);
}

/// Исполнители: пустой откат («0x» в error.data) — тот же признак, что у решения 526.
#[test]
fn recorded_executor_sells_are_already_recognized() {
    let found: Vec<_> = rows()
        .into_iter()
        .filter(|(name, _)| name.starts_with("исполнитель"))
        .collect();
    assert_eq!(found.len(), 3);
    for (name, r) in found {
        assert!(remeasure_bare::is_bare_revert(&r), "{name}");
        assert!(!remeasure::is_min_out(&r), "{name}");
    }
}

/// Прежние виды ответа: селектор в тексте (SMARS) и в returnData; первый откат решает, успех — None.
#[test]
fn the_former_answers_are_read_as_before() {
    let exit = req(Side::Sell, &bounded());
    let reply = |status: &str, data: &str, text: &str| -> CallResult {
        let error = json!({"code": 3, "message": text});
        let v = json!({"status": status, "returnData": data, "gasUsed": "0x1", "error": error});
        serde_json::from_value(v).unwrap()
    };
    let low = "V2TooLittleReceived";
    let smars = reply("0x0", "0x", "execution reverted: 0x849eaf98");
    let data = reply("0x0", "0x849eaf98", "execution reverted");
    let other = reply("0x0", "0x", "execution reverted: STF");
    let fine = reply("0x1", "0x849eaf98", "");
    assert_eq!(exit_short(&exit, &[fine.clone(), smars.clone()]), Some(low));
    assert_eq!(exit_short(&exit, &[data]), Some(low));
    assert_eq!(exit_short(&exit, &[other, smars]), None);
    assert_eq!(exit_short(&exit, &[fine]), None);
}
