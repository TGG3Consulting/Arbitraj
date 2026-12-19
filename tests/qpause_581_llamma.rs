//! Файл: tests/qpause_581_llamma.rs
//! Что делает: решение 581, этап 2 (LLAMMA), T1–T3 на записи Ethereum (tests/data/qpause_581_llamma/
//! llamma_26665324.json.gz, H = 26 665 324, публичный узел, только чтение — README.md папки): четыре AMM сборок v1
//! (три класса кода: 0xafca…f11b, 0x8eed…f0c8, 0x90d1…2bf5 и рынок mint 0xed32…6da1):
//! - класс по коду: v1 → хвост есть; mint 0.3.7 (0x136e…a696) и V2 0.4.3 (0xbf6f…7442) — свои классы; чужой код → нет;
//! - состояние из слотов раскладки v1 + хвоста кода: limit_p_o = price_oracle() и max(fee, p_o[1]) = dynamic_fee(),
//!   _base_price = get_base_price(), _p_oracle_up(active_band) = p_oracle_up() того же блока;
//! - T1: get_dy формулы = get_dxdy контракта до wei на всех точках с полным расходом; неполный расход и полосы вне
//!   окна — None (не выдумываем);
//! - T3: proven по точкам стороны → true; точка +1 wei → false; одна годная точка → false.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::math::{llamma_v1, llamma_exp, llamma_swap, ladder_proof}, quote::side_fit,
//! flate2, sha2.

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::core::types::LadderPoint;
use arb::core::types::llamma::Formula;
use arb::venues::bsc_dex::math::{ladder_proof, llamma_exp, llamma_swap, llamma_v1};
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

const DIR: &str = "tests/data/qpause_581_llamma";
const FILE: &str = "llamma_26665324.json.gz";
/// Имена слотов записи в порядке llamma_v1::SLOTS.
const NAMES: [&str; 10] =
    ["fee", "rate", "rate_time", "rate_mul", "active_band", "min_band", "max_band", "old_p_o", "old_dfee", "prev_p_o_time"];

/// Запись, сверенная с sha256.txt. Ошибок нет (тест падает).
fn record() -> Value {
    let b = std::fs::read(format!("{DIR}/{FILE}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}/sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(FILE)).unwrap().split_whitespace().next().unwrap();
    assert_eq!(hex::encode(Sha256::digest(&b)), want);
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

/// Слово hex записи. Ошибок нет.
fn word(v: &Value) -> U256 {
    U256::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

/// Код hex записи. Ошибок нет.
fn code(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().unwrap().trim_start_matches("0x")).unwrap()
}

/// Состояние формулы из записи AMM тем же build, что у бота. Ошибок нет.
fn formula(d: &Value, r: &Value) -> Formula {
    let slots = NAMES.map(|n| word(&r["slots"][n]));
    let bands: Vec<[U256; 2]> =
        r["bands"].as_array().unwrap().iter().map(|b| [word(&b[0]), word(&b[1])]).collect();
    let (lo, hi) = llamma_v1::window(&slots).unwrap();
    assert_eq!((lo, hi - lo + 1), (r["first_band"].as_i64().unwrap(), bands.len() as i64));
    llamma_v1::build(&code(&r["code"]), &slots, word(&r["price"]), d["timestamp"].as_u64().unwrap(), bands).unwrap()
}

/// Точки стороны: (запрошено, потрачено, получено); ответ-ошибка пропускается. Ошибок нет.
fn points(r: &Value, side: usize) -> Vec<(U256, U256, U256)> {
    let mut out = Vec::new();
    for p in r["get_dxdy"][side].as_array().unwrap() {
        let Some(raw) = p[1].as_str() else { continue };
        let b = hex::decode(raw.trim_start_matches("0x")).unwrap();
        let q: U256 = p[0].as_str().unwrap().parse().unwrap();
        out.push((q, U256::from_be_slice(&b[..32]), U256::from_be_slice(&b[32..64])));
    }
    out
}

#[test]
fn class_by_code() {
    let d = record();
    for r in d["amms"].as_array().unwrap() {
        assert!(llamma_v1::tail(&code(&r["code"])).is_some(), "{}", r["amm"]);
    }
    // Другие классы (mint 0.3.7 0x136e…a696, V2 0.4.3 0xbf6f…7442) — свои сборки в CLASSES (tests/qpause_581_llamma_classes.rs);
    // код с изменённым байтом — ни одного класса.
    for r in d["other"].as_array().unwrap() {
        let mut c = code(&r["code"]);
        assert!(llamma_v1::tail(&c).is_some(), "{}", r["amm"]);
        c[100] ^= 1;
        assert!(llamma_v1::tail(&c).is_none(), "{}", r["amm"]);
    }
}

#[test]
fn state_matches_getters() {
    let d = record();
    for r in d["amms"].as_array().unwrap() {
        let f = formula(&d, r);
        let p_o = llamma_v1::limit_p_o(&f).unwrap();
        assert_eq!(p_o[0], word(&r["getters"]["price_oracle"]), "{}", r["amm"]);
        assert_eq!(f.fee.max(p_o[1]), word(&r["getters"]["dynamic_fee"]));
        assert_eq!(llamma_v1::base_price(&f).unwrap(), word(&r["getters"]["get_base_price"]));
        assert_eq!(llamma_exp::p_oracle_up(&f, f.bands_at[0]).unwrap(), word(&r["p_oracle_up_active"]));
        let back: Formula = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        assert_eq!(back, f);
    }
}

#[test]
fn t1_get_dy_equals_contract_to_wei() {
    let d = record();
    let (mut full, mut none) = (0, 0);
    for r in d["amms"].as_array().unwrap() {
        let f = formula(&d, r);
        for side in 0..2 {
            for (q, spent, got) in points(r, side) {
                let mine = llamma_swap::get_dy(&f, side, q);
                if spent == q {
                    assert_eq!(mine, Some(got), "{} side {side} q {q}", r["amm"]);
                    full += 1;
                } else {
                    assert_eq!(mine, None, "{} side {side} q {q}", r["amm"]);
                    none += 1;
                }
            }
        }
    }
    assert_eq!((full, none), (79, 33));
}

#[test]
fn t3_proven_on_points() {
    let d = record();
    let min_out = min_units_for(Decimal::ONE).unwrap();
    let mut sides = 0;
    for r in d["amms"].as_array().unwrap() {
        let f = formula(&d, r);
        for side in 0..2 {
            let mut pts: Vec<LadderPoint> = points(r, side)
                .into_iter()
                .filter(|(q, spent, got)| spent == q && !got.is_zero())
                .map(|(_, amount_in, amount_out)| LadderPoint { amount_in, amount_out })
                .collect();
            if pts.len() < 2 {
                continue;
            }
            let f1 = |x| llamma_swap::get_dy(&f, side, x);
            assert!(ladder_proof::proven(&pts, min_out, f1), "{} side {side}", r["amm"]);
            assert!(!ladder_proof::proven(&pts[pts.len() - 1..], min_out, f1));
            let last = pts.len() - 1;
            pts[last].amount_out += U256::ONE;
            assert!(!ladder_proof::proven(&pts, min_out, f1));
            sides += 1;
        }
    }
    assert!(sides >= 7, "{sides}");
}
