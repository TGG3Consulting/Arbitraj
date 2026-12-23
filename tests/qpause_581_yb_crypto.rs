//! Файл: tests/qpause_581_yb_crypto.rs
//! Что делает: решение 581, этап 2 (YieldBasis cryptopool) на записи Ethereum (tests/data/qpause_581_fluid_yb/
//! yb_crypto_26693112.json.gz, блок 26 693 112, публичный узел, только чтение — README.md папки):
//! - 4 пула поколения v2.1.0d (MATH 0x7983…2e51, VIEW 0x3504…d31f): get_dy формулой (math/yb_crypto.rs) по геттерам
//!   того же блока = get_dy пула до wei во всех 72 точках; proven → true, точка +1 wei → false;
//! - 4 пула v3.0.0 (MATH 0xbfdd…ea13, VIEW 0x1d78…c867, POLICY — YBOraclizedPolicy) — tests/qpause_581_yb_v3.rs;
//! - П3: newton_D (ветка рампы A) = ответу MATH обеих сборок до wei на балансах 8 пулов (yb_newton_26693364.json.gz,
//!   блок 26 693 364): рампы ни у одного пула не было (initial_A_gamma_time = 0), поэтому сверен сам расчёт.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::math::{yb_crypto, ladder_proof}, core::types::yield_basis_crypto, flate2, sha2.

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::core::types::LadderPoint;
use arb::core::types::yield_basis_crypto::{CryptoFacts, Fee};
use arb::venues::bsc_dex::math::{ladder_proof, yb_crypto};
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

const DIR: &str = "tests/data/qpause_581_fluid_yb";
const FILE: &str = "yb_crypto_26693112.json.gz";
const NEWTON: &str = "yb_newton_26693364.json.gz";

/// Запись, сверенная с sha256.txt. Ошибок нет (тест падает).
fn record(file: &str) -> Value {
    let b = std::fs::read(format!("{DIR}/{file}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}/sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(file)).unwrap().split_whitespace().next().unwrap();
    assert_eq!(hex::encode(Sha256::digest(&b)), want);
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

/// Слово hex со смещением (в словах); None — ответ-ошибка. Ошибок нет.
fn word(v: &Value, i: usize) -> Option<U256> {
    let b = hex::decode(v.as_str()?.trim_start_matches("0x")).ok()?;
    Some(U256::from_be_slice(&b[32 * i..32 * i + 32]))
}

#[test]
fn v21d_get_dy_equals_pool_to_wei() {
    let d = record(FILE);
    let min_out = min_units_for(Decimal::ONE).unwrap();
    let (mut n, mut v3) = (0, 0);
    for p in d["pools"].as_array().unwrap() {
        let g = |k: &str| word(&p["getters"][k], 0);
        let math = format!("{:x}", g("MATH()").unwrap());
        if !math.starts_with("79839c2d") {
            assert!(math.starts_with("bfddf58c"), "{math}");
            assert!(g("POLICY()").is_some());
            v3 += 1;
            continue;
        }
        assert!(format!("{:x}", g("VIEW()").unwrap()).starts_with("35048188"));
        let c = CryptoFacts {
            precisions: [word(&p["getters"]["precisions()"], 0).unwrap(), word(&p["getters"]["precisions()"], 1).unwrap()],
            balances: [g("balances(uint256)0").unwrap(), g("balances(uint256)1").unwrap()],
            price_scale: g("price_scale()").unwrap(),
            a: g("A()").unwrap(),
            gamma: g("gamma()").unwrap(),
            d: g("D()").unwrap(),
            ramping: g("future_A_gamma_time()").unwrap() > g("last_timestamp()").unwrap(),
            packed_fee: g("packed_fee_params()").unwrap(),
            fee: Fee::V2,
        };
        for side in 0..2 {
            let mut pts: Vec<LadderPoint> = Vec::new();
            for q in p["points"][side].as_array().unwrap() {
                let Some(out) = word(&q[1], 0) else { continue };
                let x: U256 = q[0].as_str().unwrap().parse().unwrap();
                assert_eq!(yb_crypto::get_dy(&c, side, x), Some(out), "{} {side} {x}", p["cryptopool"]);
                n += 1;
                if !out.is_zero() {
                    pts.push(LadderPoint { amount_in: x, amount_out: out });
                }
            }
            let f = |x| yb_crypto::get_dy(&c, side, x);
            assert!(ladder_proof::proven(&pts, min_out, f));
            pts[1].amount_out += U256::ONE;
            assert!(!ladder_proof::proven(&pts, min_out, f));
        }
    }
    assert_eq!((n, v3), (72, 4));
}

#[test]
fn newton_d_equals_math_contract_to_wei() {
    let d = record(NEWTON);
    let e = U256::from(10u64.pow(18));
    let pools = d["pools"].as_array().unwrap();
    for p in pools {
        assert_eq!(word(&p["initial_A_gamma_time"], 0), Some(U256::ZERO));
        let w = |k: &str, i: usize| word(&p[k], i).unwrap();
        let b = |i: usize| word(&p["balances"][i], 0).unwrap();
        let xp = [b(0) * w("precisions", 0), b(1) * w("price_scale", 0) * w("precisions", 1) / e];
        assert_eq!(yb_crypto::newton_d(w("A", 0), xp), Some(w("newton_D", 0)), "{}", p["cryptopool"]);
    }
    assert_eq!(pools.len(), 8);
}
