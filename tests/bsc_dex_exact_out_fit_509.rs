//! Файл: tests/bsc_dex_exact_out_fit_509.rs
//! Что делает: решение 509 (п. 3) — подбор входа под точный выход (quote/exact_out_fit.rs fit) по прямой формуле пула
//! на ЗАПИСАННЫХ пулах без обратной формулы:
//! - Solidly stable (tests/data/solidly_fee_2026-11-14/state.json — 9 пулов usdfi/veplus/magicfox, блок 133593628);
//! - StableSwap Nomiswap (tests/data/nomiswap_stable_2026-11-15/probe.json — пары и getAmountOut цепи).
//!
//! Нужный выход — getAmountOut цепи на записанном входе. Проверка: прямой расчёт на подобранном входе x даёт выход
//! ≥ нужного и не больше нужного + выход одной единицы входа (±1 ед.), x не хуже записанного входа (тот же выход); число прямых расчётов не
//! больше предела.
//!
//! Решение 620 (К9): подбор сменился — у прежних видов он даёт тот же вход, что старый (tests/exact_out_common/old.rs), в допуске
//! (same). Сверх пулов выше: DODO PMM (числа официальных тестов контракта — tests/bsc_dex_dodo_math.rs) и лесенки PMM от оракула
//! (tests/data/ladder_edge_620 — Metric BSC и iZiSwap Base).
//! От чего зависит: arb::venues::bsc_dex::quote::{exact_out_fit, pmm_ladder}, math::{stableswap_nomi, swap_dodo}, pools::load_nomi,
//! solidly273_common.

#[path = "exact_out_common/old.rs"]
mod old;
#[path = "solidly273_common/mod.rs"]
mod solidly273_common;

use std::cell::Cell;

use alloy_primitives::{Address, U256};
use serde_json::Value;

use arb::core::types::{LadderPoint, PoolState};
use arb::venues::bsc_dex::math::stableswap_nomi;
use arb::venues::bsc_dex::math::swap_dodo::{PmmState, RState, sell_base_token, sell_quote_token};
use arb::venues::bsc_dex::pools::load_nomi;
use arb::venues::bsc_dex::quote::exact_out_fit::fit;
use arb::venues::bsc_dex::quote::pmm_ladder;
use solidly273_common::{fee_of, load, ours, samples};

/// Предел прямых расчётов в тесте (значение настройки dex.exact_out_fit_max_iters для проверки).
const ITERS: usize = 64;

/// Прямая формула пула.
type Pay<'a> = &'a dyn Fn(U256) -> Option<U256>;

/// Предел, при котором старый подбор доходит до конца на всех записях.
const LONG: usize = 512;

/// Решение 620 (К9): новый подбор против старого. Новый дошёл до конца — входы расходятся не больше чем на 1/`part` цены одной
/// единицы выхода; упёрся в предел — не дороже старого при том же пределе больше чем на цену единицы выхода.
fn same(label: &str, want: U256, part: u64, f: Pay) {
    let calls = Cell::new(0usize);
    let pay = |x: U256| {
        calls.set(calls.get() + 1);
        f(x)
    };
    let (new, _) = fit(want, ITERS, pay).unwrap_or_else(|| panic!("{label}: новый не нашёл вход"));
    let (full, _) = old::fit(want, LONG, f).unwrap_or_else(|| panic!("{label}: старый не нашёл вход"));
    if new.abs_diff(full) <= full / (want * U256::from(part)) + U256::ONE {
        return;
    }
    assert_eq!(calls.get(), ITERS, "{label}: новый {new}, старый {full}");
    if let Some((short, _)) = old::fit(want, ITERS, f) {
        assert!(new <= short + short / want + U256::ONE, "{label}: новый {new} дороже старого {short}");
    }
}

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
    same(label, want, 1024, f);
    calls.get()
}

/// DODO PMM: пул DSP (R = 1) и DVM (R > 1) официальных тестов контракта, обе стороны DSP.
#[test]
fn dodo_official_pools_match_the_old_fit() {
    let e18 = |n: u64| U256::from(n) * U256::from(10u8).pow(U256::from(18u8));
    let k = e18(1) / U256::from(10u8);
    let full = e18(1000);
    let dsp = PmmState { i: e18(1), k, b: full, q: full, b0: full, q0: full, r: RState::One };
    let dvm = PmmState { i: e18(100), k, b: e18(10), q: U256::ZERO, b0: e18(10), q0: U256::ZERO, r: RState::AboveOne };
    let cases: [(&str, U256, Pay); 3] = [
        ("DSP база", e18(1), &|x| Some(sell_base_token(&dsp, x)?.0)),
        ("DSP котируемая", e18(100), &|x| Some(sell_quote_token(&dsp, x)?.0)),
        ("DVM котируемая", e18(200), &|x| Some(sell_quote_token(&dvm, x)?.0)),
    ];
    for (name, x, f) in cases {
        same(name, f(x).unwrap(), 1024, f);
    }
}

/// Лесенки PMM от оракула: выход каждой записанной точки. Средняя цена между точками не монотонна — допуск в цену единицы.
#[test]
fn recorded_ladders_match_the_old_fit() {
    let mut n = 0;
    for net in ["bsc", "base"] {
        let text = std::fs::read_to_string(format!("tests/data/ladder_edge_620/{net}.json")).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        for side in v["pools"][0]["points"].as_array().unwrap() {
            let one = |p: &Value| LadderPoint { amount_in: dec(&p[0]), amount_out: dec(&p[1]) };
            let points: Vec<LadderPoint> = side.as_array().unwrap().iter().map(one).collect();
            for p in &points {
                let label = format!("{net}: выход {}", p.amount_out);
                same(&label, p.amount_out, 1, &|x| pmm_ladder::out(&points, x));
                n += 1;
            }
        }
    }
    assert!(n >= 40, "точек {n}");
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
