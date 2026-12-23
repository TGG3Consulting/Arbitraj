//! Файл: tests/qpause_581_fluid_yb.rs
//! Что делает: решение 581, этап 2 (Р2-1, условие релиза) — T1/T3 Fluid DEX Lite и YieldBasis VirtualPool на записях
//! Ethereum (tests/data/qpause_581_fluid_yb, только чтение, README.md папки):
//! - Fluid Lite: блок 25 928 919 (архивный узел; с блока ≤ 26 494 988 пары DexLite не инициализированы —
//!   DexNotInitialized, как в tests/data/first_run_dex_2026-11-26/fluid_dex_lite_ethereum.json.gz): _swapIn формулой
//!   (math/fluid_lite_swap.rs) по слотам 2/3/4 и времени блока = estimateSwapSingle резолвера до wei;
//! - YieldBasis: блок 26 666 082, все рынки с virtual_pool: формула VirtualPool (math/yb_virtual.rs) по get_state, price,
//!   fee AMM и balances/totalSupply пула залога = get_dy виртуального пула до wei;
//! - П2: 48 откатов узла (12 Fluid, 36 YieldBasis) — формула None;
//! - T3: proven по точкам стороны → true; точка +1 wei → false.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::math::{fluid_lite_swap, yb_virtual, ladder_proof}, core::types, flate2, sha2.

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::core::types::LadderPoint;
use arb::core::types::fluid_dex_lite::Slots;
use arb::core::types::yield_basis::{LevState, Limits};
use arb::core::types::yield_basis_virtual::VirtualFacts;
use arb::venues::bsc_dex::math::{fluid_lite_swap, ladder_proof, yb_virtual};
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

/// Слово hex (первые 32 байта ответа). None — ответ-ошибка. Ошибок нет.
fn word(v: &Value) -> Option<U256> {
    let b = hex::decode(v.as_str()?.trim_start_matches("0x")).ok()?;
    Some(U256::from_be_slice(&b[..32]))
}

/// Адрес из слова hex. Ошибок нет.
fn addr(v: &Value) -> Address {
    let s = v.as_str().unwrap().trim_start_matches("0x");
    s[s.len() - 40..].parse().unwrap()
}

/// Точки стороны: (вход, выход) с ответом узла, по возрастанию входа. Ошибок нет.
fn points(side: &Value) -> Vec<LadderPoint> {
    side.as_array()
        .unwrap()
        .iter()
        .filter_map(|p| {
            let out = word(&p[1]).filter(|v| !v.is_zero())?;
            Some(LadderPoint { amount_in: p[0].as_str().unwrap().parse().unwrap(), amount_out: out })
        })
        .collect()
}

/// П2: где узел откатил вызов, формула обязана дать None. Возвращает число откатов. Ошибок нет (тест падает).
fn refused(side: &Value, f: impl Fn(U256) -> Option<U256>, what: &str) -> usize {
    let bad: Vec<_> = side.as_array().unwrap().iter().filter(|p| word(&p[1]).is_none()).collect();
    for p in &bad {
        assert_eq!(p[1]["error"]["code"].as_i64(), Some(3), "откат контракта, не сбой узла: {p}");
        assert_eq!(f(p[0].as_str().unwrap().parse().unwrap()), None, "{what} {p}");
    }
    bad.len()
}

/// T1 и T3 стороны по формуле f; возвращает число точек. Ошибок нет (тест падает).
fn check(pts: &mut [LadderPoint], f: impl Fn(U256) -> Option<U256> + Copy, what: &str) -> usize {
    for p in pts.iter() {
        assert_eq!(f(p.amount_in), Some(p.amount_out), "{what} x {}", p.amount_in);
    }
    let min_out = min_units_for(Decimal::ONE).unwrap();
    if pts.len() >= 2 {
        assert!(ladder_proof::proven(pts, min_out, f), "{what}");
        pts[0].amount_out += U256::ONE;
        assert!(!ladder_proof::proven(pts, min_out, f), "{what}");
    }
    pts.len()
}

#[test]
fn fluid_lite_swap_in_equals_resolver_to_wei() {
    let d = record("fluid_25928919.json.gz");
    let (mut n, mut none) = (0, 0);
    for p in d["fluid"].as_array().unwrap() {
        let s = Slots {
            dex_variables: word(&p["slots"][0]).unwrap(),
            center_shift: word(&p["slots"][1]).unwrap(),
            range_shift: word(&p["slots"][2]).unwrap(),
            external_center: None,
            center: None,
            timestamp: d["timestamp"].as_u64().unwrap(),
        };
        for side in 0..2 {
            let mut pts = points(&p["points"][side]);
            none += refused(&p["points"][side], |x| fluid_lite_swap::swap_in(&s, side == 0, x), "fluid");
            n += check(&mut pts, |x| fluid_lite_swap::swap_in(&s, side == 0, x), "fluid");
        }
    }
    assert_eq!((n, none), (24, 12));
}

#[test]
fn yield_basis_virtual_equals_get_dy_to_wei() {
    let d = record("yb_26666082.json.gz");
    let (mut n, mut none) = (0, 0);
    for m in d["yb"].as_array().unwrap() {
        let st = hex::decode(m["get_state"].as_str().unwrap().trim_start_matches("0x")).unwrap();
        let w = |i: usize| U256::from_be_slice(&st[32 * i..32 * i + 32]);
        let dec = word(&m["lp_decimals"]).unwrap().to::<u32>();
        let stable = addr(&m["stable"]);
        assert_eq!(addr(&m["coins"][0]), stable);
        let amm = LevState {
            index: m["index"].as_u64().unwrap(),
            amm: addr(&m["amm"]),
            stable,
            lp: addr(&m["cryptopool"]),
            oracle: addr(&m["oracle"]),
            lt: addr(&m["lt"]),
            collateral: w(0),
            debt: w(1),
            price: word(&m["price"]).unwrap(),
            precision: U256::from(10u64.pow(18 - dec)),
            fee: word(&m["fee"]).unwrap(),
            cash: [U256::ZERO; 2],
            limits: Limits::Always,
            killed: !word(&m["is_killed"]).unwrap().is_zero(),
        };
        let v = VirtualFacts {
            amm,
            stables: word(&m["balances"][0]).unwrap(),
            cryptos: word(&m["balances"][1]).unwrap(),
            supply: word(&m["totalSupply"]).unwrap(),
        };
        for side in 0..2 {
            let mut pts = points(&m["points"][side]);
            none += refused(&m["points"][side], |x| yb_virtual::out(&v, side, x), "yb");
            n += check(&mut pts, |x| yb_virtual::out(&v, side, x), "yb");
        }
    }
    assert_eq!((n, none), (162, 36));
}
