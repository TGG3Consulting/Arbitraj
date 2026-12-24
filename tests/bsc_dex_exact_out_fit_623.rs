//! Файл: tests/bsc_dex_exact_out_fit_623.rs
//! Что проверяет: П9 (решения 509 в, 623) — подбор входа под точный выход у пулов без обратной формулы на записях BSC:
//! - DODO DVM / DPP / DSP (tests/data/dodo_query/responses.json, querySellBase / querySellQuote): прямой расчёт бота равен ответу
//!   пула до единицы, кроме одного известного отказа;
//! - WooFi (tests/data/woofi/ladder.json): лесенка query, входы — между ступенями.
//!
//! Кто вызывает: cargo test. От чего зависит: exact_out_fit_common, arb::venues::bsc_dex::{math, pools, quote}. Моков нет.

mod exact_out_fit_common;

use alloy::sol_types::SolCall;
use alloy_primitives::U256;
use serde_json::Value;

use arb::core::types::LadderPoint;
use arb::venues::bsc_dex::math::swap_dodo::{PmmState, sell_base_token, sell_quote_token};
use arb::venues::bsc_dex::pools::abi_dodo::IDodoPool;
use arb::venues::bsc_dex::pools::load_dodo::{net_after_fees, rstate};
use arb::venues::bsc_dex::quote::pmm_ladder;
use exact_out_fit_common::check;

fn word(raw: &str, i: usize) -> U256 {
    let h = raw.trim_start_matches("0x");
    U256::from_str_radix(&h[64 * i..64 * (i + 1)], 16).unwrap()
}

fn dec(v: &Value) -> U256 {
    U256::from_str_radix(v.as_str().unwrap(), 10).unwrap()
}

fn data(name: &str) -> Value {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).expect(name)).unwrap()
}

/// Ответ вызова записи по ABI бота. Паника — не по ABI.
fn decoded<C: SolCall>(v: &Value) -> C::Return {
    C::abi_decode_returns(&alloy_primitives::hex::decode(v.as_str().unwrap()).unwrap()).expect("ABI бота")
}

/// Известный отказ бота (DECISIONS, решение 623): пул DPPAdvanced старого шаблона 0x7f607012… отдаёт на этом входе весь
/// резерв базы, а расчёт бота отказывает — числитель округлился в 0 (math/dodo_math.rs, откат «should not be zero», который
/// есть у других шаблонов). Только этот пул, сторона и вход.
const DODO_REFUSED: (&str, &str, &str) = ("0x8d5a14e2f5814a4c9484233ae1c206754a631b1e", "quote", "500000000863011");

/// DODO: состояние — разбором бота (load_dodo.rs), прямой расчёт = querySellBase / querySellQuote, подбор под этот выход.
/// Из 67 ответов записи 66 совпадают точно, один — известный отказ DODO_REFUSED (ровно None).
#[test]
fn dodo_recorded_pools() {
    let rec = data("dodo_query/responses.json");
    let (mut n, mut exact, mut refused) = (0, 0, 0);
    let mut kinds = std::collections::BTreeSet::new();
    for p in rec["pools"].as_array().unwrap() {
        let s = decoded::<IDodoPool::getPMMStateForCallCall>(&p["getPMMStateForCall()"]);
        let fee = decoded::<IDodoPool::getUserFeeRateCall>(&p["getUserFeeRate"]);
        let r = rstate(s.R.to::<u8>()).expect("R");
        let state = PmmState { i: s.i, k: s.K, b: s.B, q: s.Q, b0: s.B0, q0: s.Q0, r };
        for q in p["quotes"].as_array().unwrap() {
            let base = q["side"] == "base";
            let f = |x: U256| {
                let gross = if base { sell_base_token(&state, x) } else { sell_quote_token(&state, x) }?.0;
                net_after_fees(gross, fee.lpFeeRate, fee.mtFeeRate)
            };
            let (dx, want) = (dec(&q["in"]), word(q["out"].as_str().unwrap(), 0));
            let label = format!("{} {} {} {dx}", p["kind"], p["pool"], q["side"]);
            if (p["pool"].as_str(), q["side"].as_str(), q["in"].as_str())
                == (Some(DODO_REFUSED.0), Some(DODO_REFUSED.1), Some(DODO_REFUSED.2))
            {
                assert_eq!(f(dx), None, "{label}: известный отказ");
                let whole = net_after_fees(s.B, fee.lpFeeRate, fee.mtFeeRate);
                assert_eq!(whole, Some(want), "{label}: пул отдал не весь резерв");
                refused += 1;
                continue;
            }
            assert_eq!(f(dx), Some(want), "{label}: прямой расчёт");
            exact += 1;
            if !want.is_zero() {
                check(&label, dx, want, &f);
                n += 1;
            }
        }
        kinds.insert(p["kind"].to_string());
    }
    assert_eq!((exact, refused), (66, 1), "точных совпадений и известных отказов");
    assert!(n >= 20 && kinds.len() == 3, "образцов {n}, видов {kinds:?}");
}

/// WooFi: подбор по лесенке цен пула под ответы query между ступенями.
#[test]
fn woofi_recorded_ladder() {
    let rec = data("woofi/ladder.json");
    let mut n = 0;
    for p in rec["pairs"].as_array().unwrap() {
        for (side, mid) in [("quote_in", "between_quote_in"), ("base_in", "between_base_in")] {
            let row = |x: &Value| LadderPoint { amount_in: dec(&x["in"]), amount_out: dec(&x["out"]) };
            let ladder: Vec<LadderPoint> = p[side].as_array().unwrap().iter().map(row).collect();
            let f = |x: U256| pmm_ladder::out(&ladder, x);
            for m in p[mid].as_array().unwrap().iter().map(row) {
                // Нужный выход — расчёт бота на записанном входе: сам query между ступенями сверяет bsc_dex_pmm_ladder.rs.
                check(&format!("{} {side}", p["base"]), m.amount_in, f(m.amount_in).unwrap(), &f);
                n += 1;
            }
        }
    }
    assert!(n >= 6, "образцов {n}");
}
