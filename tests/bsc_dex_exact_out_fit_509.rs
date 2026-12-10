//! Файл: tests/bsc_dex_exact_out_fit_509.rs
//! Что делает: решение 509 (п. 3) — подбор входа под точный выход (quote/exact_out_fit.rs fit) по прямой формуле пула
//! на ЗАПИСАННЫХ пулах без обратной формулы:
//! - Solidly stable (tests/data/solidly_fee_2026-11-14/state.json — 9 пулов usdfi/veplus/magicfox, блок 133593628);
//! - StableSwap Nomiswap (tests/data/nomiswap_stable_2026-11-15/probe.json — пары и getAmountOut цепи).
//!
//! Нужный выход — getAmountOut цепи на записанном входе. Проверка: прямой расчёт на подобранном входе x даёт выход
//! ≥ нужного и не больше нужного + выход одной единицы входа (±1 ед.), x не хуже записанного входа (тот же выход); число прямых расчётов не
//! больше предела.
//! От чего зависит: arb::venues::bsc_dex::quote::exact_out_fit, math::stableswap_nomi, pools::load_nomi, solidly273_common.

#[path = "solidly273_common/mod.rs"]
mod solidly273_common;

use std::cell::Cell;

use alloy_primitives::{Address, U256};
use serde_json::Value;

use arb::core::types::PoolState;
use arb::venues::bsc_dex::math::stableswap_nomi;
use arb::venues::bsc_dex::pools::load_nomi;
use arb::venues::bsc_dex::quote::exact_out_fit::fit;
use solidly273_common::{fee_of, load, ours, samples};

/// Предел прямых расчётов в тесте (значение настройки dex.exact_out_fit_max_iters для проверки).
const ITERS: usize = 64;

/// Подбор и проверки (см. шапку). Возвращает число прямых расчётов.
fn check(label: &str, recorded_in: U256, want: U256, f: &dyn Fn(U256) -> Option<U256>) -> usize {
    let calls = Cell::new(0usize);
    let pay = |x: U256| {
        calls.set(calls.get() + 1);
        f(x)
    };
    let (x, y) = fit(want, ITERS, pay).unwrap_or_else(|| panic!("{label}: вход не подобран"));
    assert!(calls.get() <= ITERS, "{label}: {} расчётов", calls.get());
    assert_eq!(f(x), Some(y), "{label}: выход — факт прямого расчёта");
    assert!(y >= want, "{label}: выход {y} < {want}");
    // Выход на подобранном входе — нужный ±1 единица шага входа: перебор не больше, чем даёт одна единица входа (у
    // стабильных кривых выход по входу немонотонен на 1–2 wei — решение 304, поэтому «x − 1 мало» не требуется).
    let unit = f(x).zip(f(x - U256::ONE)).map_or(U256::ZERO, |(a, b)| a.saturating_sub(b));
    assert!(y - want <= unit.max(U256::ONE), "{label}: выход {y} больше нужного {want} больше чем на шаг {unit}");
    // Не хуже записанного входа: выход не больше выхода на записанном входе + шаг (вход может отличаться внутри «плато»
    // одинакового выхода, если предел расчётов кончился до его края).
    let at_rec = f(recorded_in).unwrap_or_default();
    assert!(x <= recorded_in || y <= at_rec + unit.max(U256::ONE), "{label}: вход {x} хуже записанного {recorded_in}");
    calls.get()
}

#[test]
fn solidly_stable_recorded_pools() {
    let s = load("state.json");
    let mut n = 0;
    for (dex, d, p, a, t, want) in samples(&s) {
        if !p["metadata"]["st"].as_bool().unwrap() || want.is_zero() {
            continue;
        }
        let fee = fee_of(&dex, &d, &p);
        let f = |x: U256| ours(&fee, &p, x, &t);
        check(&format!("{dex} {} {t}", p["pool"]), a, want, &f);
        n += 1;
    }
    assert!(n >= 12, "stable-образцов {n}");
}

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/nomiswap_stable_2026-11-15/");

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

fn word(raw: &str, i: usize) -> U256 {
    let h = raw.trim_start_matches("0x");
    U256::from_str_radix(&h[64 * i..64 * (i + 1)], 16).unwrap()
}

fn dec(v: &Value) -> U256 {
    U256::from_str_radix(v.as_str().unwrap(), 10).unwrap()
}

fn mult(p: &Value, k: &str) -> u128 {
    p[k].as_str().unwrap().parse().unwrap()
}

#[test]
fn nomiswap_stableswap_recorded_pairs() {
    let probe: Value =
        serde_json::from_str(&std::fs::read_to_string(format!("{DIR}probe.json")).unwrap()).unwrap();
    let mut n = 0;
    for p in probe["pairs"].as_array().unwrap() {
        let r = p["getReserves"].as_str().unwrap();
        let st = load_nomi::state(
            addr(&p["token0"]),
            (addr(&p["token0"]), addr(&p["token1"])),
            (word(r, 0), word(r, 1)),
            p["swapFee"].as_str().unwrap().parse().unwrap(),
            dec(&p["getA"]),
            (mult(p, "token0PrecisionMultiplier"), mult(p, "token1PrecisionMultiplier")),
        )
        .expect("состояние");
        let PoolState::StableSwap(d) = st else { panic!("не StableSwap") };
        for g in p["getAmountOut"].as_array().unwrap() {
            let side = g[0].as_u64().unwrap() as usize;
            let (i, j) = if side == 0 { (0, 1) } else { (1, 0) };
            let (dx, want) = (dec(&g[1]), dec(&g[2]));
            if want.is_zero() {
                continue;
            }
            let f = |x: U256| {
                stableswap_nomi::amount_out(i, j, x, &d.balances, &d.rates, d.amp, d.fee, d.amp_precision, d.max_rounds)
            };
            check(&format!("{} {i}->{j}", p["pair"]), dx, want, &f);
            n += 1;
        }
    }
    assert!(n >= 20, "образцов {n}");
}
