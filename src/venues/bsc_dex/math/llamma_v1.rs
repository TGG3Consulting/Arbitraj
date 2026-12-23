//! Файл: venues/bsc_dex/math/llamma_v1.rs
//! Что делает: решение 581 (этап 2, LLAMMA) — класс сборки по коду контракта и состояние AMM на блоке:
//! - класс кода: исполняемая часть (без хвоста неизменяемых) совпала по длине и keccak с одной из сборок CLASSES —
//!   сравнение с константами этого файла (не с настройкой dex.llamma_runtime_classes, у неё своя сверка в pools/llamma.rs);
//!   исходники — sourcify (рынки 0x847d…7e64, 0x6be6…07b1, 0x90d1…2bf5 — vyper 0.3.10; 0xfa96…c6fd — 0.3.9;
//!   0x136e…a696, 0x3741…06e4 — 0.3.7; 0xbf6f…7442 — V2, 0.4.3, curve_std/snekmate); сборка их компилятором
//!   дала те же keccak у всех семи (0.3.7 собрал критик 23.12: код совпал побайтно, раскладка — из той же сборки);
//! - раскладка хранилища класса: v1 и 0.3.9 — fee 2, rate 4, rate_time 5, rate_mul 6, active_band 7, min_band 8,
//!   max_band 9, old_p_o 12, old_dfee 13, prev_p_o_time 14; 0.3.7 — то же, но price_oracle_contract 12, old_p_o 13,
//!   old_dfee 14, prev_p_o_time 15; V2 — fee 1, rate 2, rate_time 3, rate_mul 4, active 5, min 6, max 7, _price_oracle 8,
//!   old_p_o 9, old_dfee 10, prev_p_o_time 11; полосы — геттеры bands_x / bands_y;
//! - неизменяемые — хвост кода (code_layout у всех классов): BORROWED_PRECISION 32, COLLATERAL_PRECISION 96,
//!   BASE_PRICE 128, A 160, LOG_A_RATIO 320, MAX_ORACLE_DN_POW 352; оракул v1 и 0.3.9 — хвост 384;
//! - limit_p_o (V1/V2 — с пределом 10¹⁸ − 1, Old — без), _rate_mul (Old additive — сложением), _base_price.
//!
//! `unsafe_*` — wrapping U256 (деление на 0 даёт 0, как EVM), остальное checked → None (контракт откатился бы).
//! Кто вызывает: math/llamma_exp.rs, math/llamma_swap.rs, pools/llamma_formula.rs; тесты (tests/qpause_581_llamma*.rs).
//! От чего зависит: core/types/llamma.rs (Formula, Math).
//! Настройки: нет (константы — из исходника и сборки контракта).

use alloy_primitives::{Address, B256, U256, b256, keccak256};

use crate::core::types::llamma::{Formula, Math};

/// Класс сборки: длина и keccak исполняемой части, длина хвоста, слоты в порядке чтения (fee, rate, rate_time,
/// rate_mul, active_band, min_band, max_band, old_p_o, old_dfee, prev_p_o_time), слот оракула (None — хвост 384),
/// математика.
pub struct Class {
    body: usize,
    hash: B256,
    tail: usize,
    pub slots: [u64; 10],
    pub oracle_slot: Option<u64>,
    pub math: Math,
}
const S_V1: [u64; 10] = [2, 4, 5, 6, 7, 8, 9, 12, 13, 14];
const S_037: [u64; 10] = [2, 4, 5, 6, 7, 8, 9, 13, 14, 15];
const S_V2: [u64; 10] = [1, 2, 3, 4, 5, 6, 7, 9, 10, 11];
const OLD: Math = Math::Old { additive: false, floor: false };
const CLASSES: [Class; 7] = [
    Class { body: 23541, hash: b256!("a98308a5003d5431c8c009447120609f4aaaa94f8e87f4d0783e8176cd539bd9"), tail: 416, slots: S_V1, oracle_slot: None, math: Math::V1 },
    Class { body: 23741, hash: b256!("0c11eec9bff60f8eb72450dca5adf39c2010b3e206d47b4d8cc76fbcaed0e2d8"), tail: 416, slots: S_V1, oracle_slot: None, math: Math::V1 },
    Class { body: 23758, hash: b256!("77fad7baac76dbe119d5701a2a067929a161db1285e8564eaa84f199de418cf8"), tail: 416, slots: S_V1, oracle_slot: None, math: Math::V1 },
    Class { body: 23524, hash: b256!("6749ee5dbe5867d6b468048b48040b720852e1952c4eb52ba144caf10b6ab85d"), tail: 416, slots: S_V1, oracle_slot: None, math: Math::Old { additive: false, floor: true } },
    Class { body: 24131, hash: b256!("1e853979f80783b181dbcd786aeb4c7d81fb1139a3ba7c24487416768715d560"), tail: 384, slots: S_037, oracle_slot: Some(12), math: Math::Old { additive: true, floor: false } },
    Class { body: 24146, hash: b256!("c9be392bff5f50f0c3dc4f3893f209f29b0b455cc86e0a04d706f5457170ba6b"), tail: 384, slots: S_037, oracle_slot: Some(12), math: OLD },
    Class { body: 22831, hash: b256!("c0c55286f588dcf49265694c4c8db7eea054af07ecf8c07fe57bdd95575e265d"), tail: 416, slots: S_V2, oracle_slot: Some(8), math: Math::V2 },
];
/// Слоты отображений bands_x, bands_y (v1) — справочно; полосы читаются геттерами.
pub const BANDS: [u64; 2] = [15, 16];
/// MAX_TICKS контракта: окно чтения полос — active_band ± MAX_TICKS в пределах [min_band, max_band].
pub const MAX_TICKS: i64 = 50;
const E18: u128 = 1_000_000_000_000_000_000;
const PREV_P_O_DELAY: u64 = 120;
const MAX_P_O_CHG: u128 = 12_500 * 100_000_000_000_000;

/// Класс и хвост неизменяемых по коду. None — код не из CLASSES. Ошибок нет.
pub fn class(code: &[u8]) -> Option<(&'static Class, &[u8])> {
    CLASSES
        .iter()
        .find(|c| code.len() == c.body + c.tail && keccak256(&code[..c.body]) == c.hash)
        .map(|c| (c, &code[c.body..]))
}

/// Хвост неизменяемых, если код — сборка из CLASSES. Ошибок нет.
pub fn tail(code: &[u8]) -> Option<&[u8]> {
    class(code).map(|(_, t)| t)
}

/// Слово хвоста по смещению code_layout.
fn word(tail: &[u8], at: usize) -> U256 {
    U256::from_be_slice(&tail[at..at + 32])
}

/// Адрес оракула: хвост 384 (v1, 0.3.9) или значение слота класса. None — хвост короче. Ошибок нет.
pub fn oracle(c: &Class, tail: &[u8], slot_value: Option<U256>) -> Option<Address> {
    let w = match c.oracle_slot {
        None => (tail.len() >= 416).then(|| word(tail, 384))?,
        Some(_) => slot_value?,
    };
    Some(Address::from_word(B256::from(w)))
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
    around([a?, lo?, hi?])
}

/// То же по [active_band, min_band, max_band]. None — active вне [min, max]. Ошибок нет.
pub fn around([a, lo, hi]: [i64; 3]) -> Option<(i64, i64)> {
    let (l, h) = (lo.max(a.checked_sub(MAX_TICKS)?), hi.min(a.checked_add(MAX_TICKS)?));
    (l..=h).contains(&a).then_some((l, h))
}

/// Состояние формулы из чтений одного блока. None — код не из CLASSES, номер полосы вне i64, окно не то.
pub fn build(code: &[u8], slots: &[U256; 10], price: U256, timestamp: u64, bands: Vec<[U256; 2]>) -> Option<Formula> {
    let (c, t) = class(code)?;
    let (first_band, last) = window(slots)?;
    if bands.len() as i64 != last - first_band + 1 {
        return None;
    }
    Some(Formula {
        math: c.math,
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
        oracle: oracle(c, t, None).unwrap_or_default(),
        ready: None,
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
    if let Some(r) = f.ready {
        return Some(r.p_o); // перед сделкой — геттерами того же блока (решение 581, Б1; pools/llamma_order.rs)
    }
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
        ratio = ud(num, delay);
        if !matches!(f.math, Math::Old { .. }) {
            ratio = ratio.min(e - U256::ONE);
        }
    }
    Some([p_new, ratio])
}

/// _base_price на блоке: BASE_PRICE · _rate_mul / 10^18. None — откат.
pub fn base_price(f: &Formula) -> Option<U256> {
    if let Some(r) = f.ready {
        return Some(r.base_price);
    }
    let dt = U256::from(f.timestamp).checked_sub(f.rate_time)?;
    let rate_mul = if matches!(f.math, Math::Old { additive: true, .. }) {
        f.rate_mul.checked_add(f.rate.checked_mul(dt)?)?
    } else {
        ud(f.rate_mul.checked_mul(e18().checked_add(f.rate.checked_mul(dt)?)?)?, e18())
    };
    Some(ud(f.base_price.checked_mul(rate_mul)?, e18()))
}
