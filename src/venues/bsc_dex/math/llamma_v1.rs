//! Файл: venues/bsc_dex/math/llamma_v1.rs
//! Что делает: решение 581 (этап 2, LLAMMA) — поколение v1 по коду контракта и состояние AMM на блоке:
//! - класс кода: исполняемая часть (без хвоста неизменяемых) совпала по длине и keccak с одной из трёх сборок
//!   vyper 0.3.10, сверенных с исходниками sourcify (LLAMMA-crvUSDAMM.vy рынков 0x847d…7e64, 0x6be6…07b1, 0x90d1…2bf5;
//!   сборка здесь `vyper -f bytecode_runtime,layout` дала те же keccak, что строки dex.llamma_runtime_classes Ethereum);
//!   у всех трёх одна математика обмена (get_dy, _get_dxdy, calc_swap_out, _p_oracle_up, _get_y0, get_dynamic_fee —
//!   тексты совпадают; limit_p_o отличается только локальной переменной old_ratio) и одна раскладка;
//! - раскладка хранилища v1 (storage_layout той же сборки): fee 2, rate 4, rate_time 5, rate_mul 6, active_band 7,
//!   min_band 8, max_band 9, old_p_o 12, old_dfee 13, prev_p_o_time 14, bands_x 15, bands_y 16 (HashMap —
//!   keccak(слот ‖ ключ), int256 — доп. код; сверено с геттерами на записи);
//! - неизменяемые — хвост кода (code_layout): BORROWED_PRECISION 32, COLLATERAL_PRECISION 96, BASE_PRICE 128, A 160,
//!   LOG_A_RATIO 320, MAX_ORACLE_DN_POW 352, price_oracle_contract 384; хвост 416 байт;
//! - limit_p_o (AMM.vy :243-290), _rate_mul (:342-349), _base_price (:362-369), _p_oracle_up (:382-428, exp solmate).
//!
//! Иные классы (0.3.7, 0.3.9, V2 0.4.3) — другая математика или раскладка: формулы нет, лесенка.
//! `unsafe_*` — wrapping U256 (деление на 0 даёт 0, как EVM), остальное checked → None (контракт откатился бы).
//! Кто вызывает: math/llamma_swap.rs, pools/llamma_formula.rs; тесты (tests/qpause_581_llamma.rs).
//! От чего зависит: core/types/llamma.rs (Formula).
//! Настройки: нет (константы — из исходника и сборки контракта).

use alloy_primitives::{Address, B256, U256, b256, keccak256};

use crate::core::types::llamma::Formula;

/// Сборки v1: (длина исполняемой части, keccak исполняемой части).
const CLASSES: [(usize, B256); 3] = [
    (23541, b256!("a98308a5003d5431c8c009447120609f4aaaa94f8e87f4d0783e8176cd539bd9")),
    (23741, b256!("0c11eec9bff60f8eb72450dca5adf39c2010b3e206d47b4d8cc76fbcaed0e2d8")),
    (23758, b256!("77fad7baac76dbe119d5701a2a067929a161db1285e8564eaa84f199de418cf8")),
];
/// Хвост неизменяемых v1, байт.
const TAIL: usize = 416;
/// Слоты в порядке чтения: fee, rate, rate_time, rate_mul, active_band, min_band, max_band, old_p_o, old_dfee,
/// prev_p_o_time.
pub const SLOTS: [u64; 10] = [2, 4, 5, 6, 7, 8, 9, 12, 13, 14];
/// Слоты отображений bands_x, bands_y.
pub const BANDS: [u64; 2] = [15, 16];
/// MAX_TICKS контракта: окно чтения полос — active_band ± MAX_TICKS в пределах [min_band, max_band].
pub const MAX_TICKS: i64 = 50;
const E18: u128 = 1_000_000_000_000_000_000;
const PREV_P_O_DELAY: u64 = 120;
const MAX_P_O_CHG: u128 = 12_500 * 100_000_000_000_000;

/// Хвост неизменяемых, если код — сборка v1. Ошибок нет.
pub fn tail(code: &[u8]) -> Option<&[u8]> {
    CLASSES
        .iter()
        .find(|(len, hash)| code.len() == len + TAIL && keccak256(&code[..*len]) == *hash)
        .map(|(len, _)| &code[*len..])
}

/// Слово хвоста по смещению code_layout.
fn word(tail: &[u8], at: usize) -> U256 {
    U256::from_be_slice(&tail[at..at + 32])
}

/// Адрес оракула (price_oracle_contract) из хвоста v1. Ошибок нет.
pub fn oracle(tail: &[u8]) -> Address {
    Address::from_word(B256::from(word(tail, 384)))
}

/// int256 из слова (доп. код) в i64; None — вне i64.
pub fn band_number(v: U256) -> Option<i64> {
    let neg = v.bit(255);
    let abs = if neg { v.wrapping_neg() } else { v };
    let a = i64::try_from(abs).ok()?;
    Some(if neg { -a } else { a })
}

/// Окно полос [нижняя, верхняя] по слотам чтения (active ± MAX_TICKS ∩ [min, max]). None — номер вне i64.
pub fn window(slots: &[U256; 10]) -> Option<(i64, i64)> {
    let [a, lo, hi] = [slots[4], slots[5], slots[6]].map(band_number);
    let (a, lo, hi) = (a?, lo?, hi?);
    let (l, h) = (lo.max(a.checked_sub(MAX_TICKS)?), hi.min(a.checked_add(MAX_TICKS)?));
    (l..=h).contains(&a).then_some((l, h))
}

/// Состояние формулы из чтений одного блока. None — код не v1, номер полосы вне i64, окно не то.
pub fn build(code: &[u8], slots: &[U256; 10], price: U256, timestamp: u64, bands: Vec<[U256; 2]>) -> Option<Formula> {
    let t = tail(code)?;
    let (first_band, last) = window(slots)?;
    if bands.len() as i64 != last - first_band + 1 {
        return None;
    }
    Some(Formula {
        timestamp,
        price,
        fee: slots[0],
        rate: slots[1],
        rate_time: slots[2],
        rate_mul: slots[3],
        bands_at: [band_number(slots[4])?, band_number(slots[5])?, band_number(slots[6])?],
        old_p_o: slots[7],
        old_dfee: slots[8],
        prev_p_o_time: slots[9],
        precisions: [word(t, 32), word(t, 96)],
        base_price: word(t, 128),
        a: word(t, 160),
        log_a_ratio: word(t, 320),
        max_oracle_dn_pow: word(t, 352),
        first_band,
        bands,
    })
}

/// unsafe_div: деление на 0 — 0 (EVM DIV).
pub(super) fn ud(a: U256, b: U256) -> U256 {
    a.checked_div(b).unwrap_or_default()
}

/// 10^18.
pub(super) fn e18() -> U256 {
    U256::from(E18)
}

/// limit_p_o(price) на блоке: [p_o, доля динамической комиссии]. None — откат.
pub fn limit_p_o(f: &Formula) -> Option<[U256; 2]> {
    let (p, e) = (f.price, e18());
    let delay = U256::from(PREV_P_O_DELAY);
    let chg = U256::from(MAX_P_O_CHG);
    let floor = (e * e) / chg;
    let since = U256::from(f.timestamp).checked_sub(f.prev_p_o_time)?;
    let dt = delay - delay.min(since);
    let (mut p_new, mut ratio) = (p, U256::ZERO);
    if !dt.is_zero() {
        let old = f.old_p_o;
        if p > old {
            ratio = ud(old.checked_mul(e)?, p);
            if ratio < floor {
                p_new = ud(old.checked_mul(chg)?, e);
                ratio = floor;
            }
        } else {
            ratio = ud(p.checked_mul(e)?, old);
            if ratio < floor {
                p_new = ud(old.checked_mul(e)?, chg);
                ratio = floor;
            }
        }
        let cube = ud(ratio.wrapping_pow(U256::from(3u8)), e * e);
        let num = e.wrapping_add(f.old_dfee).wrapping_sub(cube).wrapping_mul(dt);
        ratio = ud(num, delay).min(e - U256::ONE);
    }
    Some([p_new, ratio])
}

/// _base_price на блоке: BASE_PRICE · _rate_mul / 10^18. None — откат.
pub fn base_price(f: &Formula) -> Option<U256> {
    let dt = U256::from(f.timestamp).checked_sub(f.rate_time)?;
    let grow = e18().checked_add(f.rate.checked_mul(dt)?)?;
    let rate_mul = ud(f.rate_mul.checked_mul(grow)?, e18());
    Some(ud(f.base_price.checked_mul(rate_mul)?, e18()))
}
