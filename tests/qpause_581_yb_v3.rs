//! Файл: tests/qpause_581_yb_v3.rs
//! Что делает: решение 581, этап 2 (YieldBasis cryptopool v3.0.0, POLICY = YBOraclizedPolicy) на записях Ethereum
//! (tests/data/qpause_581_fluid_yb/yb_v3_*.json.gz, публичные узлы, только чтение — README.md папки): 4 пула, 3 блока —
//! 26 693 096 (отчёты Pyth BTC и ETH свежие), 26 693 176 (BTC — 12 с, ETH старый), 26 693 312 (оба старые):
//! - факт: при свежем отчёте комиссия политики зависит от суммы и стороны, при старом — постоянная;
//! - комиссия (math/yb_policy.rs) = fee_calc пула, get_dy (math/yb_crypto.rs) = get_dy пула до wei во всех 432 точках;
//! - proven → true, точка +1 wei → false; код политики узнаётся, чужой — нет;
//! - точный выход: найденный вход даёт не меньше просимого, на единицу меньший вход — меньше (комиссия скачет от суммы).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{math::{yb_crypto, ladder_proof}, pools::yield_basis_crypto}, flate2, sha2.

use std::collections::BTreeSet;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::core::types::LadderPoint;
use arb::core::types::yield_basis_crypto::{CryptoFacts, Fee};
use arb::venues::bsc_dex::math::{ladder_proof, yb_crypto};
use arb::venues::bsc_dex::pools::yield_basis_policy::{is_oraclized, policy};
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

const DIR: &str = "tests/data/qpause_581_fluid_yb";

/// Запись, сверенная с sha256.txt. Ошибок нет (тест падает).
fn record(name: &str) -> Value {
    let b = std::fs::read(format!("{DIR}/{name}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}/sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(name)).unwrap().split_whitespace().next().unwrap();
    assert_eq!(hex::encode(Sha256::digest(&b)), want);
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

/// Слова ответа узла. Ошибок нет (тест падает).
fn words<const N: usize>(v: &Value) -> [U256; N] {
    let b = hex::decode(v.as_str().unwrap().trim_start_matches("0x")).unwrap();
    std::array::from_fn(|i| U256::from_be_slice(&b[32 * i..32 * i + 32]))
}

/// Состояние пула и политики из записи — той же сборкой, что у бота (pools/yield_basis_crypto.rs policy).
fn facts(d: &Value, p: &Value) -> CryptoFacts {
    let g = |k: &str| words::<1>(&p["getters"][k])[0];
    let q = |k: &str| &p["policy"][k];
    let now = U256::from(d["timestamp"].as_u64().unwrap());
    let killed = !words::<1>(q("is_killed()"))[0].is_zero();
    let a = words::<1>(q("cached_A()"))[0];
    let set = policy(Address::ZERO, killed, words(q("config()")), words(q("state()")), a, words(q("get_report()")), now);
    CryptoFacts {
        precisions: words(&p["getters"]["precisions()"]),
        balances: [g("balances(uint256)0"), g("balances(uint256)1")],
        price_scale: g("price_scale()"),
        a: g("A()"),
        gamma: g("gamma()"),
        d: g("D()"),
        ramping: g("future_A_gamma_time()") > g("last_timestamp()"),
        packed_fee: g("packed_fee_params()"),
        fee: Fee::V3(Some(Box::new(set))),
    }
}

/// Проверки одной записи: (точек, сторон, где комиссия узла менялась от суммы).
fn run(name: &str) -> (usize, usize) {
    let d = record(name);
    let min_out = min_units_for(Decimal::ONE).unwrap();
    let (mut n, mut varied) = (0, 0);
    for p in d["pools"].as_array().unwrap() {
        let mut code = hex::decode(p["policyCode"].as_str().unwrap().trim_start_matches("0x")).unwrap();
        assert!(is_oraclized(&code));
        code[100] ^= 1;
        assert!(!is_oraclized(&code));
        let c = facts(&d, p);
        for side in 0..2 {
            let f = |x| yb_crypto::get_dy(&c, side, x);
            let (mut pts, mut fees) = (Vec::new(), BTreeSet::new());
            for q in p["points"][side].as_array().unwrap() {
                let x: U256 = q[0].as_str().unwrap().parse().unwrap();
                let out = words::<1>(&q[1])[0];
                assert_eq!(f(x), Some(out), "{name} {} {side} {x}", p["cryptopool"]);
                fees.insert(words::<1>(&q[2])[0]);
                n += 1;
                if !out.is_zero() {
                    pts.push(LadderPoint { amount_in: x, amount_out: out });
                }
            }
            varied += usize::from(fees.len() > 1);
            assert!(ladder_proof::proven(&pts, min_out, f));
            for q in pts.iter().filter(|q| q.amount_out > U256::ONE) {
                let want = q.amount_out - U256::ONE;
                let (x, y) = ladder_proof::swapped(&pts, false, want, f).unwrap();
                assert!(y >= want && x <= q.amount_in);
                assert!(f(x - U256::ONE).is_none_or(|v| v < want), "{name} {side} {want}");
            }
            pts[1].amount_out += U256::ONE;
            assert!(!ladder_proof::proven(&pts, min_out, f));
        }
    }
    (n, varied)
}

#[test]
fn fresh_reports_fee_depends_on_amount_and_is_exact() {
    assert_eq!(run("yb_v3_26693096.json.gz"), (144, 4));
    assert_eq!(run("yb_v3_26693176.json.gz"), (144, 3));
}

#[test]
fn stale_reports_constant_fee_and_exact() {
    assert_eq!(run("yb_v3_26693312.json.gz"), (144, 0));
}
