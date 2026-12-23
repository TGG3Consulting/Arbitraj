//! Файл: tests/qpause_581_ambient.rs
//! Что делает: решение 581, этап 2 (Ambient), T1/T3 на записи Ethereum (tests/data/qpause_581_ambient/
//! ambient_26666113.json.gz, H = 26 666 113, публичный узел, только чтение — README.md папки):
//! - poolHash = keccak(abi.encode(base, quote, poolIdx)) записи;
//! - T1: calcImpact формулой (math/croc_impact.rs) по словам readSlot того же блока = ответ CrocImpact до wei
//!   (baseFlow, quoteFlow, finalPrice) в 64 точках: ETH/USDC и ETH/USDT, buy × inBase, 8 сумм;
//! - swap_out (вход бота: inBase = buy) = |credit| узла при полном расходе;
//! - нет слова — Stop::Missing (формулы нет), а не выдуманный ответ;
//! - T3: proven по точкам стороны бота → true; точка +1 wei → false;
//! - Б1: без любого одного слова формула кончается перед первой точкой, которой оно нужно (ladder_proof::prefix).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::math::{croc_impact, croc_curve, ladder_proof}, quote::side_fit, flate2, sha2.

use std::collections::HashMap;

use alloy_primitives::{Address, B256, U256};
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::core::types::LadderPoint;
use arb::core::types::ambient::Formula;
use arb::venues::bsc_dex::math::croc_impact::{self as ci, Reads, Stop, Swap};
use arb::venues::bsc_dex::math::ladder_proof::{self, Got};
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

const DIR: &str = "tests/data/qpause_581_ambient";
const FILE: &str = "ambient_26666113.json.gz";

/// Запись, сверенная с sha256.txt. Ошибок нет (тест падает).
fn record() -> Value {
    let b = std::fs::read(format!("{DIR}/{FILE}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}/sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(FILE)).unwrap().split_whitespace().next().unwrap();
    assert_eq!(hex::encode(Sha256::digest(&b)), want);
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

/// Число hex. Ошибок нет.
fn hexnum(s: &str) -> U256 {
    U256::from_str_radix(s.trim_start_matches("0x"), 16).unwrap()
}

/// Слова записи: слот → значение. Ошибок нет.
fn words(d: &Value) -> HashMap<B256, U256> {
    d["slots"].as_object().unwrap().iter().map(|(k, v)| (B256::from(hexnum(k)), hexnum(v.as_str().unwrap()))).collect()
}

/// Ответ узла (baseFlow, quoteFlow, finalPrice); None — откат. Ошибок нет.
fn answer(ret: &Value) -> Option<(i128, i128, u128)> {
    let b = hex::decode(ret.as_str()?.trim_start_matches("0x")).ok()?;
    let w = |i: usize| U256::from_be_slice(&b[32 * i..32 * i + 32]);
    let s = |v: U256| i128::try_from(alloy_primitives::I256::from_raw(v)).unwrap();
    Some((s(w(0)), s(w(1)), u128::try_from(w(2)).unwrap()))
}

#[test]
fn t1_calc_impact_equals_node_to_wei() {
    let d = record();
    let w = words(&d);
    let mut n = 0;
    for p in d["pools"].as_array().unwrap() {
        let addr = |k: &str| p[k].as_str().unwrap().parse::<Address>().unwrap();
        let h = ci::pool_hash(addr("base"), addr("quote"), U256::from(p["index"].as_u64().unwrap()));
        assert_eq!(h, p["poolHash"].as_str().unwrap().parse::<B256>().unwrap());
        let r = Reads { hash: h, words: &w };
        let (c, fee, take) = ci::curve(&r).unwrap();
        for pt in p["points"].as_array().unwrap() {
            let want = answer(&pt["ret"]).expect("ответ узла");
            let s = Swap {
                buy: pt["buy"].as_bool().unwrap(),
                in_base: pt["inBase"].as_bool().unwrap(),
                qty: pt["qty"].as_str().unwrap().parse().unwrap(),
                limit: pt["limit"].as_str().unwrap().parse().unwrap(),
            };
            assert_eq!(ci::calc_impact(&r, fee, take, c, s), Ok(want), "{pt}");
            n += 1;
        }
    }
    assert_eq!(n, 64);
}

/// Точки стороны бота (inBase = buy) пула: (вход, выход). Ошибок нет.
fn side_points(p: &Value, side: usize) -> Vec<LadderPoint> {
    let buy = side == 0;
    let mut out: Vec<LadderPoint> = p["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|pt| pt["buy"].as_bool() == Some(buy) && pt["inBase"].as_bool() == Some(buy))
        .filter_map(|pt| {
            let (b, q, _) = answer(&pt["ret"])?;
            let (debit, credit) = if buy { (b, q) } else { (q, b) };
            Some(LadderPoint { amount_in: U256::from(debit.unsigned_abs()), amount_out: U256::from(credit.unsigned_abs()) })
        })
        .collect();
    out.sort_by_key(|p| p.amount_in);
    out
}

#[test]
fn swap_out_proven_and_missing_word() {
    let d = record();
    let w = words(&d);
    let min_out = min_units_for(Decimal::ONE).unwrap();
    for p in d["pools"].as_array().unwrap() {
        let h: B256 = p["poolHash"].as_str().unwrap().parse().unwrap();
        let f = Formula { pool_hash: h, words: w.clone() };
        for side in 0..2 {
            let mut pts = side_points(p, side);
            assert_eq!(pts.len(), 8);
            for q in &pts {
                assert_eq!(ci::swap_out(&f, side, q.amount_in), Ok(q.amount_out));
            }
            let g = |x| ci::swap_out(&f, side, x).ok();
            assert!(ladder_proof::proven(&pts, min_out, g));
            pts[7].amount_out += U256::ONE;
            assert!(!ladder_proof::proven(&pts, min_out, g));
        }
        let mut less = w.clone();
        less.remove(&ci::spec_slot(h));
        let f = Formula { pool_hash: h, words: less };
        assert_eq!(ci::swap_out(&f, 0, U256::from(10u64.pow(12))), Err(Stop::Missing(ci::spec_slot(h))));
    }
}

#[test]
fn formula_stops_before_missing_word() {
    let d = record();
    let w = words(&d);
    let min_out = min_units_for(Decimal::ONE).unwrap();
    let mut cut = 0;
    for p in d["pools"].as_array().unwrap() {
        let h: B256 = p["poolHash"].as_str().unwrap().parse().unwrap();
        for side in 0..2 {
            let pts = side_points(p, side);
            let count = |f: &Formula, pts: &[LadderPoint]| {
                ladder_proof::prefix(pts, min_out, |x| match ci::swap_out(f, side, x) {
                    Ok(v) => Got::Out(v),
                    Err(Stop::Missing(_)) => Got::Missing,
                    Err(Stop::Revert) => Got::Revert,
                })
            };
            let mut f = Formula { pool_hash: h, words: w.clone() };
            assert_eq!(count(&f, &pts), 8);
            for k in w.keys() {
                let v = f.words.remove(k).unwrap();
                let n = count(&f, &pts);
                assert!(n == 8 || ci::swap_out(&f, side, pts[n].amount_in).is_err() || n == 0);
                cut += usize::from((2..8).contains(&n));
                f.words.insert(*k, v);
            }
            let mut bad = pts.clone();
            bad[3].amount_out += U256::ONE;
            assert_eq!(count(&f, &bad), 0, "расхождение, а не нехватка — стороны нет целиком");
        }
    }
    assert!(cut > 0);
}
