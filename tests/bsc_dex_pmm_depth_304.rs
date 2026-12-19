//! Решение 304, TASKS (вопрос п. 1 про DODO PMM): глубина PMM в полосе ищется от пробы (доля целевого баланса B0/Q0),
//! а не с 1 wei. Данные — официальные векторы контракта DODOEX/contractV2 (как в tests/bsc_dex_dodo_math.rs):
//! DVM «buy & sell» (i=100e18, K=0.1e18, свежий односторонний пул B=10e18, Q=0) и DSP (i=1e18, K=0.1e18,
//! B=B0=Q=Q0=1000e18, R=ONE). Без сети и моков.
use alloy_primitives::U256;
use arb::venues::bsc_dex::math::swap_dodo::{PmmState, RState, adjusted_target, get_mid_price, sell_quote_token};
use arb::venues::bsc_dex::quote::pmm_depth::side;

fn one() -> U256 {
    U256::from(10u8).pow(U256::from(18u8))
}
fn e18(n: u64) -> U256 {
    U256::from(n) * one()
}

/// DVM как getPMMState (DVMStorage.sol): Q0=0, R=ABOVE_ONE, B0 — adjustedTarget.
fn dvm_one_sided() -> PmmState {
    let mut s = PmmState { i: e18(100), k: one() / U256::from(10u8), b: e18(10), q: U256::ZERO, b0: U256::ZERO, q0: U256::ZERO, r: RState::AboveOne };
    adjusted_target(&mut s).unwrap();
    s
}

#[test]
fn one_sided_dvm_buy_depth_is_not_zero() {
    let s = dvm_one_sided();
    // Условие ошибки: на 1 wei встречного выход базы — 0 (цена монеты 100 встречного), прежний поиск давал глубину 0.
    assert_eq!(sell_quote_token(&s, U256::from(1u8)).unwrap().0, U256::ZERO);
    let (depth, full) = side(&s, true, 0.01, true).expect("глубина покупки");
    assert!(full);
    assert!(depth > U256::ZERO, "покупка в одностороннем пуле: глубина не 0");
    // На найденной глубине средняя цена базы в полосе 1 % от средней цены кривой.
    let out = sell_quote_token(&s, depth).unwrap().0;
    let mid = get_mid_price(&s).unwrap();
    assert!(depth * one() / out <= mid * U256::from(10_100u64) / U256::from(10_000u64));
    let (sell, _) = side(&s, true, 0.01, false).expect("глубина продажи");
    assert!(sell > U256::ZERO);
}

#[test]
fn two_sided_dsp_both_sides_in_band() {
    let s = PmmState { i: one(), k: one() / U256::from(10u8), b: e18(1000), q: e18(1000), b0: e18(1000), q0: e18(1000), r: RState::One };
    for coin_is_base in [true, false] {
        for buy in [true, false] {
            let (depth, full) = side(&s, coin_is_base, 0.01, buy).expect("глубина");
            assert!(full && depth > U256::ZERO, "база {coin_is_base}, покупка {buy}");
            // Полоса 1 % при K=0.1 — малая доля целевого баланса 1000e18, но больше пробы (1000e18/10^6).
            assert!(depth < e18(1000) && depth > e18(1000) / U256::from(1_000_000u64));
        }
    }
}
