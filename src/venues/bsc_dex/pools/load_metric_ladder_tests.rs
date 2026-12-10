//! Тест решения 497 (Р20, вариант А) на ЗАПИСАННЫХ ответах квотера quoteIzi (tests/data/izi_2026-11-15/probe.json:
//! quoteIzi_raw — блок 133668333, quoteIzi_raw_edges — края пулов, блок 133677207). Каждый записанный ответ берётся
//! как ответ на ПЕРВУЮ сумму лесенки: край (неполный вход или откат «execution reverted») — вторая пачка не нужна,
//! отправлен 1 элемент; полный выход — вторая пачка с остальными суммами (итог как у одной пачки).

use super::{Answer, classify, need_rest};
use crate::venues::bsc_dex::quote::virtual_quoter;
use alloy_primitives::U256;

const PROBE: &str = include_str!("../../../../tests/data/izi_2026-11-15/probe.json");

#[test]
fn recorded_first_answer_decides_second_batch() {
    let probe: serde_json::Value = serde_json::from_str(PROBE).unwrap();
    let all = probe["quoteIzi_raw"]
        .as_array()
        .unwrap()
        .iter()
        .chain(probe["quoteIzi_raw_edges"]["answers"].as_array().unwrap());
    let (mut edges, mut full) = (0, 0);
    for q in all {
        let ans = match q["raw"].as_str() {
            // Откат пула — край (ask: SwapReverted → Edge).
            None => {
                assert!(q["error"].as_str().unwrap().contains("reverted"));
                Answer::Edge
            }
            Some(raw) => {
                let raw = alloy_primitives::hex::decode(raw).unwrap();
                let amount: U256 = q["amountIn"].as_str().unwrap().parse().unwrap();
                classify(virtual_quoter::decode(&raw, amount)).expect("ответ по ABI")
            }
        };
        let first = [ans];
        if need_rest(&first) {
            full += 1;
        } else {
            edges += 1;
        }
    }
    assert!(edges >= 5, "края записаны в обе стороны (ревью t118)");
    assert!(full > 0);
}
