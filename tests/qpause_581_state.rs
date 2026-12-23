//! Файл: tests/qpause_581_state.rs
//! Что делает: решение 581, этап 2 (критика П1, П5) на записях LLAMMA и Ambient (tests/data/qpause_581_llamma,
//! tests/data/qpause_581_ambient):
//! - П5: состояние пула с формулой за Arc (core/types/shared_arc.rs) пишется и читается без потерь, формат JSON формулы — как
//!   без Arc; старое состояние (нет полей formula, exact, proven) читается: формулы нет, сторона на лесенке;
//! - П1: точка неполного расхода с чужим выходом (записанный ± 1 wei) выпадает из доказательства, сторона остаётся
//!   доказанной, и формула дальше последней доказанной точки не отвечает.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::types::{llamma, ambient}, arb::venues::bsc_dex::{math, pools::llamma_formula}, flate2.

use std::sync::Arc;

use alloy_primitives::{Address, B256, U256};
use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::{LadderPoint, ambient, llamma};
use arb::venues::bsc_dex::math::{ladder_proof, llamma_swap, llamma_v1};
use arb::venues::bsc_dex::pools::llamma_formula;
use arb::venues::bsc_dex::quote::side_fit::min_units_for;

const SLOTS: [&str; 10] =
    ["fee", "rate", "rate_time", "rate_mul", "active_band", "min_band", "max_band", "old_p_o", "old_dfee", "prev_p_o_time"];

/// Запись без сверки sha256 (её делают tests/qpause_581_llamma*.rs и qpause_581_ambient.rs). Ошибок нет (тест падает).
fn record(path: &str) -> Value {
    let b = std::fs::read(format!("tests/data/{path}")).unwrap();
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

/// Слово hex. Ошибок нет (тест падает).
fn word(v: &Value) -> U256 {
    U256::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

/// Лесенка стороны из ответов get_dxdy, как у загрузчика: точки (потрачено, получено) и наибольшая сумма неполного расхода.
fn ladder(side: &Value) -> (Vec<LadderPoint>, Option<U256>) {
    let (mut points, mut cap) = (Vec::new(), None);
    for p in side.as_array().unwrap() {
        let b = hex::decode(p[1].as_str().unwrap().trim_start_matches("0x")).unwrap();
        let q: U256 = p[0].as_str().unwrap().parse().unwrap();
        let (amount_in, amount_out) = (U256::from_be_slice(&b[..32]), U256::from_be_slice(&b[32..]));
        if amount_out.is_zero() {
            continue;
        }
        if amount_in < q {
            cap = Some(cap.map_or(q, |c: U256| c.max(q)));
        }
        points.push(LadderPoint { amount_in, amount_out });
    }
    points.sort_unstable_by_key(|p| p.amount_in);
    points.dedup_by_key(|p| p.amount_in);
    (points, cap)
}

/// Состояния AMM записи LLAMMA: лесенка и формула — как у загрузчика (pools/llamma_quotes.rs, llamma_formula.rs).
fn llammas() -> Vec<llamma::State> {
    let d = record("qpause_581_llamma/llamma_old_26666046.json.gz");
    let min_out = min_units_for(Decimal::ONE).unwrap();
    let mut all = Vec::new();
    for r in d["amms"].as_array().unwrap() {
        let code = hex::decode(r["code"].as_str().unwrap().trim_start_matches("0x")).unwrap();
        let bands = r["bands"].as_array().unwrap().iter().map(|b| [word(&b[0]), word(&b[1])]).collect();
        let slots = SLOTS.map(|n| word(&r["slots"][n]));
        let f = llamma_v1::build(&code, &slots, word(&r["price"]), d["timestamp"].as_u64().unwrap(), bands).unwrap();
        let [(a, ca), (b, cb)] = [0, 1].map(|side| ladder(&r["get_dxdy"][side]));
        let mut s = llamma::State {
            factory: Address::ZERO,
            index: 0,
            amm: r["amm"].as_str().unwrap().parse().unwrap(),
            runtime: B256::ZERO,
            controller: Address::ZERO,
            coins: [r["coins"][0].as_str().unwrap().parse().unwrap(), r["coins"][1].as_str().unwrap().parse().unwrap()],
            levels: [a, b],
            partial_cap: [ca, cb],
            formula: None,
            exact: [false; 2],
            proven: [0; 2],
        };
        s.exact = llamma_formula::exact(&s, &f, min_out);
        s.proven = [0, 1].map(|i| llamma_formula::proof_points(&s.levels[i], s.partial_cap[i], &f, i).len());
        s.formula = Some(Arc::new(f));
        all.push(s);
    }
    all
}

#[test]
fn llamma_state_with_arc_and_old_state() {
    for s in llammas() {
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["formula"], serde_json::to_value(s.formula.as_deref().unwrap()).unwrap());
        assert_eq!(serde_json::from_value::<llamma::State>(v.clone()).unwrap(), s);
        let mut old = v;
        ["formula", "exact", "proven"].iter().for_each(|k| {
            old.as_object_mut().unwrap().remove(*k);
        });
        let old: llamma::State = serde_json::from_value(old).unwrap();
        assert_eq!((old.formula, old.exact, old.proven, old.levels), (None, [false; 2], [0; 2], s.levels));
    }
}

#[test]
fn ambient_state_with_arc_and_old_state() {
    let d = record("qpause_581_ambient/ambient_26666113.json.gz");
    let words = d["slots"].as_object().unwrap().iter().map(|(k, v)| (k.parse().unwrap(), word(v))).collect();
    let p = &d["pools"][0];
    let s = ambient::State {
        stamp: Default::default(),
        module: None,
        dex: Address::ZERO,
        market: ambient::Market {
            base: p["base"].as_str().unwrap().parse().unwrap(),
            quote: p["quote"].as_str().unwrap().parse().unwrap(),
            index: U256::from(p["index"].as_u64().unwrap()),
        },
        wrapped: Address::ZERO,
        impact: Address::ZERO,
        levels: Default::default(),
        partial_cap: [None; 2],
        formula: Some(Arc::new(ambient::Formula { pool_hash: p["poolHash"].as_str().unwrap().parse().unwrap(), words })),
        exact: [true, false],
        proven: [3, 0],
    };
    let v = serde_json::to_value(&s).unwrap();
    assert_eq!(v["formula"], serde_json::to_value(s.formula.as_deref().unwrap()).unwrap());
    assert_eq!(serde_json::from_value::<ambient::State>(v.clone()).unwrap(), s);
    let mut old = v;
    old.as_object_mut().unwrap().remove("formula");
    ["exact", "proven"].iter().for_each(|k| {
        old.as_object_mut().unwrap().remove(*k);
    });
    let old: ambient::State = serde_json::from_value(old).unwrap();
    assert!(old.formula.is_none() && old.exact == [false; 2] && old.proven == [0; 2]);
}

#[test]
fn formula_stops_at_last_proven_point() {
    let min_out = min_units_for(Decimal::ONE).unwrap();
    let mut checked = 0;
    for mut s in llammas() {
        let f = s.formula.clone().unwrap();
        for side in 0..2 {
            let n = s.levels[side].len();
            if n < 4 || s.partial_cap[side].is_none_or(|c| s.levels[side][n - 1].amount_in >= c) || !s.exact[side] {
                continue;
            }
            s.levels[side][n - 1].amount_out += U256::ONE;
            let pts = llamma_formula::proof_points(&s.levels[side], s.partial_cap[side], &f, side);
            if !llamma_formula::exact(&s, &f, min_out)[side] {
                continue; // без точки неполного расхода годных точек меньше двух — сторона на лесенке
            }
            assert_eq!(pts.len(), n - 1);
            let edge = pts[n - 2].amount_in;
            let get = |x| ladder_proof::swapped(&pts, true, x, |x| llamma_swap::get_dy(&f, side, x));
            assert!(get(edge).is_some() && get(edge + U256::ONE).is_none());
            checked += 1;
        }
    }
    assert!(checked > 0);
}
