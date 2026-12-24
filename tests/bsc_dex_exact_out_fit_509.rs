//! Файл: tests/bsc_dex_exact_out_fit_509.rs
//! Что делает: решение 509 (п. 3) — подбор входа под точный выход (quote/exact_out_fit.rs fit) по прямой формуле пула
//! на ЗАПИСАННЫХ пулах без обратной формулы:
//! - Solidly stable (tests/data/solidly_fee_2026-11-14/state.json — 9 пулов usdfi/veplus/magicfox, блок 133593628);
//! - StableSwap Nomiswap (tests/data/nomiswap_stable_2026-11-15/probe.json — пары и getAmountOut цепи);
//! - DODO DVM / DPP / DSP (tests/data/dodo_query/responses.json — querySellBase / querySellQuote; там же прямой расчёт бота
//!   равен ответу пула до единицы);
//! - WooFi (tests/data/woofi/ladder.json — лесенка query, нужный выход — ответы query между ступенями).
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

use alloy::sol_types::SolCall;
use arb::core::types::{LadderPoint, PoolState};
use arb::venues::bsc_dex::math::swap_dodo::{PmmState, sell_base_token, sell_quote_token};
use arb::venues::bsc_dex::math::stableswap_nomi;
use arb::venues::bsc_dex::pools::abi_dodo::IDodoPool;
use arb::venues::bsc_dex::pools::load_dodo::{net_after_fees, rstate};
use arb::venues::bsc_dex::pools::load_nomi;
use arb::venues::bsc_dex::quote::exact_out_fit::fit;
use arb::venues::bsc_dex::quote::pmm_ladder;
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
