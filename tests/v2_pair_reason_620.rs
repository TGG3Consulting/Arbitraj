//! Файл: tests/v2_pair_reason_620.rs
//! Что делает: решение 620 (К14) — отказ пары V2 («…: K») распознаётся, когда узел кладёт откат в error.data, а returnData
//! пуст. Запись tests/data/v2_pair_reason_620: BSC, Base, Ethereum, Arbitrum, по два узла на блоке; вызовы записи сверяются с
//! quote/v2_pair_calls.rs build. С комиссией пары сверка проходит, на 1 пипс ниже — «пара отклонила обмен» (решение 560
//! отличает этот отказ от прочих откатов).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{quote, check}. Моков нет: ответы — запись.

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::venues::bsc_dex::check::quoter_fee_pair::{REJECTED, words};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::quote::v2_pair_sim::{Sim, coin_transfer, judge, pair_k};
use arb::venues::bsc_dex::quote::{v2_pair_calls, v2_pair_quote};

#[test]
fn pair_refusal_is_read_from_error_data_on_every_network() {
    for net in ["bsc", "base", "ethereum", "arbitrum"] {
        let text = std::fs::read_to_string(format!("tests/data/v2_pair_reason_620/{net}.json")).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let addr = |k: &str| v[k].as_str().unwrap().parse::<Address>().unwrap();
        let amount = U256::from_str_radix(v["amount"].as_str().unwrap(), 10).unwrap();
        let tokens = (addr("token0"), addr("token1"));
        for (n, c) in v["cases"].as_array().unwrap().iter().enumerate() {
            let pips = c["fee_pips"].as_u64().unwrap() as u32;
            let who = (v2_pair_quote::executor(), v2_pair_quote::owner());
            let list = v2_pair_calls::build(addr("pair"), tokens, pips, amount, who).unwrap();
            let list: Vec<Value> = list
                .iter()
                .map(|x| json!({ "from": x.from, "to": x.to, "input": x.input }))
                .collect();
            assert_eq!(json!(list), c["calls"], "{net}: вызовы записи — вызовы бота");
            let fee = (U256::from(1_000_000 - pips), U256::from(1_000_000));
            for node in c["answers"].as_array().unwrap() {
                let r: Vec<CallResult> = serde_json::from_value(node.clone()).unwrap();
                let got = judge(&r, true, amount, fee, Decimal::new(1, 2));
                if n == 0 {
                    assert!(matches!(got, Sim::Ok { .. }), "{net}: {got:?}");
                    continue;
                }
                assert!(r[5].return_data.is_empty() && pair_k(&r[5]) && !coin_transfer(&r[5]), "{net}");
                assert_eq!(words(&got).unwrap().0, REJECTED, "{net}: {got:?}");
            }
        }
    }
}
