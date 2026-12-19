//! Файл: venues/bsc_dex/math/croc_impact.rs
//! Что делает: решение 581 (этап 2, Ambient) — порт CrocImpact.calcImpact / sweepSwap / adjTickLiq (lens/CrocImpact.sol
//! :50-188, CrocSwap-Protocol@d65b20f) по словам хранилища CrocSwapDex одного блока (readSlot): адреса слотов —
//! DECISIONS 581 п. 8 (пул 65545, кривая 65551, уровень 65538, terminus 65543, mezzanine 65542). Слово не прочитано —
//! Stop::Missing (формулы нет, лесенка); откат контракта — Stop::Revert. Вход стороны бота — как pools/ambient.rs
//! source: exact_in, inBase = buy, предел MAX/MIN; выход — только при полном расходе входа.
//! Кто вызывает: math/croc_census.rs, croc_curve.rs, croc_roll.rs; pools/ambient_formula.rs, quote/ambient_quote.rs;
//! тесты (tests/qpause_581_ambient.rs).
//! От чего зависит: math/croc_curve.rs, croc_roll.rs, croc_census.rs, core/types/ambient.rs (Formula).
//! Настройки: нет.

use std::collections::HashMap;

use alloy::sol_types::SolValue;
use alloy_primitives::{B256, U256, keccak256};

use crate::core::types::ambient::Formula;

use super::croc_census::{TICK_DOWN, TICK_UP, pin, seek_spill};
use super::croc_curve::{Curve, MAX_SQRT, MIN_SQRT, low128};
use super::croc_roll::{shave, swap_to_limit, tick_at};

/// Почему формулы нет: откат контракта или не прочитанное слово.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Revert,
    Missing(B256),
}
pub type R<T> = Result<T, Stop>;

/// Option → откат.
pub fn ck<T>(v: Option<T>) -> R<T> {
    v.ok_or(Stop::Revert)
}
/// require.
pub fn req(c: bool) -> R<()> {
    if c { Ok(()) } else { Err(Stop::Revert) }
}

/// Слоты StorageLayout.sol:167-178.
const LVL: u32 = 65538;
const MEZZ: u32 = 65542;
const TERM: u32 = 65543;
pub const POOL: u32 = 65545;
pub const CURVE: u32 = 65551;

/// poolHash = keccak(abi.encode(base, quote, poolIdx)) (PoolSpecs.sol:111-115).
pub fn pool_hash(base: alloy_primitives::Address, quote: alloy_primitives::Address, index: U256) -> B256 {
    keccak256((base, quote, index).abi_encode())
}
/// Слот keccak(abi.encode(ключ, база)).
pub fn slot(key: B256, base: u32) -> B256 {
    keccak256((key, U256::from(base)).abi_encode())
}
/// Слот спецификации пула: keccak(encodePacked(poolHash, uint256 65545)) — то же, что abi.encode.
pub fn spec_slot(h: B256) -> B256 {
    slot(h, POOL)
}
/// Ключ packed (poolHash ‖ n байт числа со знаком).
fn packed(h: B256, v: i32, n: usize) -> B256 {
    let mut b = h.to_vec();
    b.extend_from_slice(&v.to_be_bytes()[4 - n..]);
    keccak256(b)
}
/// Слоты terminus (int16 mezzKey), mezzanine (int8 lobbyKey), уровня (int24 тик).
pub fn term_slot(h: B256, mezz: i32) -> B256 {
    slot(packed(h, mezz, 2), TERM)
}
pub fn mezz_slot(h: B256, lobby: i32) -> B256 {
    slot(packed(h, lobby, 1), MEZZ)
}
pub fn level_slot(h: B256, tick: i32) -> B256 {
    slot(packed(h, tick, 3), LVL)
}

/// Слова одного блока: пул и прочитанные слоты.
pub struct Reads<'a> {
    pub hash: B256,
    pub words: &'a HashMap<B256, U256>,
}
impl Reads<'_> {
    fn word(&self, s: B256) -> R<U256> {
        self.words.get(&s).copied().ok_or(Stop::Missing(s))
    }
    pub fn terminus(&self, mezz: i32) -> R<U256> {
        self.word(term_slot(self.hash, mezz))
    }
    pub fn mezzanine(&self, lobby: i32) -> R<U256> {
        self.word(mezz_slot(self.hash, lobby))
    }
}

/// Directives.SwapDirective.
pub struct Swap {
    pub buy: bool,
    pub in_base: bool,
    pub qty: u128,
    pub limit: u128,
}
/// Chaining.PairFlow (base, quote) — checked int128.
#[derive(Default)]
pub struct Flow {
    pub base: i128,
    pub quote: i128,
}
impl Flow {
    pub fn add(&mut self, b: i128, q: i128) -> R<()> {
        self.base = ck(self.base.checked_add(b))?;
        self.quote = ck(self.quote.checked_add(q))?;
        Ok(())
    }
}

/// adjTickLiq: ликвидность уровня bump, сжатие у границы; следующий средний тик.
fn adj(r: &Reads, acc: &mut Flow, bump: i32, c: &mut Curve, s: &mut Swap) -> R<i32> {
    if !(TICK_DOWN + 1..TICK_UP).contains(&bump) {
        return Ok(bump);
    }
    let v = r.word(level_slot(r.hash, bump))?;
    let lots = |shift: usize| -> i128 { ((((v >> shift) & U256::from(u128::MAX >> 32usize)).to::<u128>() & !1) << 10usize) as i128 };
    let cross = lots(0) - lots(96);
    let d = if s.buy { cross } else { -cross };
    c.conc_liq = if d < 0 {
        let z = c.conc_liq.wrapping_sub(d.unsigned_abs());
        req(z < c.conc_liq)?;
        z
    } else {
        let z = c.conc_liq.wrapping_add(d as u128);
        req(z >= c.conc_liq)?;
        z
    };
    let (b, q, burn) = shave(c, s)?;
    acc.add(b, q)?;
    s.qty -= burn;
    Ok(if s.buy { bump } else { bump - 1 })
}

/// calcImpact (fee/take — из слова пула, tip 0): (baseFlow, quoteFlow, finalPrice).
pub fn calc_impact(r: &Reads, fee: u16, take: u8, mut c: Curve, mut s: Swap) -> R<(i128, i128, u128)> {
    if s.buy == (c.price >= s.limit) {
        return Ok((0, 0, c.price));
    }
    let mut acc = Flow::default();
    let mut mid = tick_at(c.price)?;
    let left = |c: &Curve, s: &Swap| (if s.buy { c.price < s.limit } else { c.price > s.limit }) && s.qty > 0;
    let mut more = true;
    while more {
        let (mut bump, spill) = pin(r, s.buy, mid)?;
        swap_to_limit(&mut c, &mut acc, &mut s, fee, take, bump)?;
        more = left(&c, &s);
        if more && spill {
            let liq = seek_spill(r, bump, s.buy)?;
            let tight = bump == liq;
            bump = liq;
            if !tight {
                swap_to_limit(&mut c, &mut acc, &mut s, fee, take, bump)?;
                more = left(&c, &s);
            }
        }
        if more {
            mid = adj(r, &mut acc, bump, &mut c, &mut s)?;
        }
    }
    Ok((acc.base, acc.quote, c.price))
}

/// Состояние кривой и комиссия из слов пула. Ошибка — слово не прочитано.
pub fn curve(r: &Reads) -> R<(Curve, u16, u8)> {
    let spec = r.word(spec_slot(r.hash))?;
    let s = slot(r.hash, CURVE);
    let one = r.word(s)?;
    let two = r.word(B256::from(U256::from_be_bytes(s.0).wrapping_add(U256::ONE)))?;
    let c = Curve {
        price: low128(one),
        ambient_seeds: low128(one >> 128usize),
        conc_liq: low128(two),
        seed_deflator: two.as_limbs()[2],
        conc_growth: two.as_limbs()[3],
    };
    Ok((c, ((spec >> 8usize).as_limbs()[0] & 0xffff) as u16, ((spec >> 24usize).as_limbs()[0] & 0xff) as u8))
}

/// Выход стороны бота (side 0 — вход base, buy) на вход qty при полном расходе; иначе — почему нет.
pub fn swap_out(f: &Formula, side: usize, qty: U256) -> R<U256> {
    let r = Reads { hash: f.pool_hash, words: &f.words };
    let (c, fee, take) = curve(&r)?;
    let buy = side == 0;
    let qty = u128::try_from(qty).ok().filter(|q| *q > 0 && *q <= i128::MAX as u128).ok_or(Stop::Revert)?;
    let s = Swap { buy, in_base: buy, qty, limit: if buy { MAX_SQRT - 1 } else { MIN_SQRT } };
    let (b, q, price) = calc_impact(&r, fee, take, c, s)?;
    let (debit, credit) = if buy { (b, q) } else { (q, b) };
    req(debit > 0 && credit < 0 && price > 0 && debit.unsigned_abs() == qty)?;
    Ok(U256::from(credit.unsigned_abs()))
}
