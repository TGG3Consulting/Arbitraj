//! Файл: tests/qpause_581_llamma_classes.rs
//! Что делает: решение 581, этап 2 (LLAMMA, все классы сборок и неполный расход) на записях Ethereum
//! (tests/data/qpause_581_llamma: llamma_26665324 — 4 AMM v1; llamma_old_26666046 — V2 0.4.3 ×3, 0.3.9 ×2, 0.3.7 ×4;
//! публичный узел, только чтение — README.md папки):
//! - класс по коду и его математика (math/llamma_v1.rs class);
//! - состояние из слотов раскладки класса = геттерам того же блока (price_oracle, dynamic_fee — где есть, get_base_price,
//!   p_oracle_up(active_band)); оракул 0.3.7 / V2 — из слота;
//! - T1: get_dxdy формулой = get_dxdy контракта до wei во всех точках с расходом, включая неполный (потрачено <
//!   запрошенного); ответ контракта (0, 0) — формула то же или None (полоса вне окна);
//! - В1 (критика): get_dy(потрачено) на точках неполного расхода против записанного выхода — сколько совпало;
//! - T3: доказательство, как у бота (pools/llamma_formula.rs: точка неполного расхода — через get_dxdy(partial_cap),
//!   не совпала — вне доказательства): доказанных сторон 7 из 8 (v1) и 16 из 18 (прочие классы).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{math::{llamma_v1, llamma_exp, llamma_swap, ladder_proof}, pools::llamma_formula,
//! quote::side_fit}, flate2, sha2.

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::core::types::LadderPoint;
use arb::core::types::llamma::{Formula, Math};
use arb::venues::bsc_dex::math::{ladder_proof, llamma_exp, llamma_swap, llamma_v1};
use arb::venues::bsc_dex::pools::llamma_formula::{proof_out, proof_points};
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

const DIR: &str = "tests/data/qpause_581_llamma";
const NAMES: [&str; 10] =
    ["fee", "rate", "rate_time", "rate_mul", "active_band", "min_band", "max_band", "old_p_o", "old_dfee", "prev_p_o_time"];

/// Запись, сверенная с sha256.txt. Ошибок нет (тест падает).
fn record(name: &str) -> Value {
    let b = std::fs::read(format!("{DIR}/{name}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}/sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(name)).unwrap().split_whitespace().next().unwrap();
    assert_eq!(hex::encode(Sha256::digest(&b)), want);
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

/// Слово hex; None — ответ-ошибка. Ошибок нет.
fn word(v: &Value) -> Option<U256> {
    Some(U256::from_str_radix(v.as_str()?.trim_start_matches("0x"), 16).unwrap())
}

/// Ожидаемая математика по адресу AMM записи.
fn math(amm: &str) -> Math {
    match &amm[..6] {
        "0x136e" => Math::Old { additive: true, floor: false },
        "0x3741" | "0xe043" | "0x1681" => Math::Old { additive: false, floor: false },
        "0xfa96" | "0xf9bd" => Math::Old { additive: false, floor: true },
        "0xbf6f" | "0x6379" | "0x0b7e" => Math::V2,
        _ => Math::V1,
    }
}

/// Состояние формулы из записи тем же build, что у бота. Ошибок нет (тест падает).
fn formula(d: &Value, r: &Value) -> Formula {
    let slots = NAMES.map(|n| word(&r["slots"][n]).unwrap());
    let bands: Vec<[U256; 2]> =
        r["bands"].as_array().unwrap().iter().map(|b| [word(&b[0]).unwrap(), word(&b[1]).unwrap()]).collect();
    let code = hex::decode(r["code"].as_str().unwrap().trim_start_matches("0x")).unwrap();
    let ts = d["timestamp"].as_u64().unwrap();
    llamma_v1::build(&code, &slots, word(&r["price"]).unwrap(), ts, bands).unwrap()
}

/// Точки стороны: (запрошено, потрачено, получено). Ошибок нет.
fn raw(r: &Value, side: usize) -> Vec<(U256, U256, U256)> {
    let mut out = Vec::new();
    for p in r["get_dxdy"][side].as_array().unwrap() {
        let Some(s) = p[1].as_str() else { continue };
        let b = hex::decode(s.trim_start_matches("0x")).unwrap();
        out.push((p[0].as_str().unwrap().parse().unwrap(), U256::from_be_slice(&b[..32]), U256::from_be_slice(&b[32..])));
    }
    out
}

/// Проверки одной записи; возвращает (точек T1, совпало get_dy(потрачено), не совпало, доказанных сторон).
fn run(name: &str) -> (usize, usize, usize, usize) {
    let d = record(name);
    let min_out = min_units_for(Decimal::ONE).unwrap();
    let (mut t1, mut eq, mut ne, mut sides) = (0, 0, 0, 0);
    for r in d["amms"].as_array().unwrap() {
        let amm = r["amm"].as_str().unwrap();
        let f = formula(&d, r);
        assert_eq!(f.math, math(amm), "{amm}");
        let p_o = llamma_v1::limit_p_o(&f).unwrap();
        assert_eq!(Some(p_o[0]), word(&r["getters"]["price_oracle"]), "{amm}");
        if let Some(fee) = word(&r["getters"]["dynamic_fee"]) {
            assert_eq!(f.fee.max(p_o[1]), fee, "{amm}");
        }
        assert_eq!(llamma_v1::base_price(&f), word(&r["getters"]["get_base_price"]), "{amm}");
        assert_eq!(llamma_exp::p_oracle_up(&f, f.bands_at[0]), word(&r["p_oracle_up_active"]), "{amm}");
        for side in 0..2 {
            let (mut pts, mut cap) = (Vec::new(), None::<U256>);
            for (q, spent, got) in raw(r, side) {
                let mine = llamma_swap::get_dxdy(&f, side, q);
                if spent.is_zero() {
                    // Контракт не нашёл ликвидности (0, 0): формула — то же или «полоса вне окна» (None), не выдумка.
                    assert!(mine.is_none() || mine == Some((spent, got)), "{amm} {side} {q}");
                    continue;
                }
                assert_eq!(mine, Some((spent, got)), "{amm} {side} {q}");
                t1 += 1;
                if got.is_zero() {
                    continue;
                }
                if spent < q {
                    cap = Some(cap.map_or(q, |c| c.max(q)));
                    if llamma_swap::get_dy(&f, side, spent) == Some(got) { eq += 1 } else { ne += 1 }
                }
                pts.push(LadderPoint { amount_in: spent, amount_out: got });
            }
            pts.sort_unstable_by_key(|p| p.amount_in);
            pts.dedup_by_key(|p| p.amount_in);
            let proof = proof_points(&pts, cap, &f, side);
            if ladder_proof::proven(&proof, min_out, |x| proof_out(cap, &f, side, x)) {
                sides += 1;
            }
        }
    }
    (t1, eq, ne, sides)
}

#[test]
fn v1_record_partial_points_and_proof() {
    let (t1, eq, ne, sides) = run("llamma_26665324.json.gz");
    assert_eq!((t1, eq, ne, sides), (98, 8, 11, 7));
}

#[test]
fn other_classes_formula_equals_contract() {
    let (t1, eq, ne, sides) = run("llamma_old_26666046.json.gz");
    assert_eq!((t1, eq, ne, sides), (252, 19, 71, 16));
}
