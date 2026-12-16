//! Файл: tests/v2_fee_router_560/rule.rs
//! Что делает: решение 560 — слова проверки «пара принимает прямой обмен» (check/quoter_fee_pair.rs words) на
//! записанных симуляциях ДРУГИХ пар (tests/data/v2_executor_balance_2026-11-15/sims.json, блок 133628447): итоги при
//! принятой комиссии — принято; записанный откат шага 5 на 1 долю ниже («…: K») — «пара отклонила обмен (K)». Записи
//! симуляций для пар BabyDogeSwap нет: принимает ли такая пара прямой обмен — не установлено. Итог стороны и ключ
//! причины — следующим шагом, вместе с check/quoter_fee_rule.rs.
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod rule).
//! От чего зависит: arb::venues::bsc_dex::{check::{quoter_fee_pair, simulate}, quote::v2_pair_sim}.

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;

use arb::venues::bsc_dex::check::quoter_fee_pair::{REJECTED, words};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::quote::v2_pair_sim::judge;

#[test]
fn pair_words_on_recorded_simulations_of_other_pairs() {
    let path = "tests/data/v2_executor_balance_2026-11-15/sims.json";
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let ratio = |p: u32| (U256::from(1_000_000 - p), U256::from(1_000_000u32));
    let mut sides = 0;
    for (id, d) in rec["dex"].as_object().unwrap() {
        for s in ["buy", "sell"].iter().map(|k| &d[*k]) {
            if s.is_null() {
                continue;
            }
            let pips = d["fee_pips"].as_u64().unwrap() as u32;
            let amount: U256 = s["amount_in"].as_str().unwrap().parse().unwrap();
            let zero_in = s["token_in"] == d["token0"];
            let ok: Vec<CallResult> = serde_json::from_value(s["ok"].clone()).unwrap();
            let taken = judge(&ok, zero_in, amount, ratio(pips), Decimal::ZERO);
            assert_eq!(words(&taken), None, "{id}: пара приняла обмен");
            // Шаг 5 на 1 долю ниже — записанный откат; шаги 0–4 те же, шаг 6 при откате не разбирается.
            let mut bad = ok[..5].to_vec();
            bad.push(serde_json::from_value(s["below_1pip_last"].clone()).unwrap());
            bad.push(ok[6].clone());
            let low = judge(&bad, zero_in, amount, ratio(pips - 1), Decimal::ZERO);
            let (said, node) = words(&low).unwrap();
            assert_eq!(said, REJECTED, "{id}");
            assert!(node.ends_with(": K"), "{id}: {node}");
            sides += 1;
        }
    }
    assert_eq!(sides, 8, "6 покупок и 2 продажи записи");
}
