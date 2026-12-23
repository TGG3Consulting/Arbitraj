//! Файл: venues/bsc_dex/quote/levels_fill.rs
//! Что делает: решение 585 ч. 4 (группа 1) — исполнение точного входа по книге уровней (PoolState::Levels) ровно по
//! правилам контракта вида и модуля шага (contracts/{CloberV1,LighterV1,Mangrove}Module.sol — тот же алгоритм):
//! - Clober V1 (clober-dex/core v1.1.0 OrderBook.sol marketOrder/_take/_expectTake L237-L282, L679-L785): по уровням цены
//!   raw = min(глубина, остаток в raw вниз); вход/выход — rawToQuote / rawToBase (вниз у выхода, вверх у входа базы);
//!   комиссия taker — один раз с суммы выхода вверх (_calculateTakerFeeAmount, точность 1e6);
//! - Lighter V1 (OrderBook.sol createMarketOrder/matchOrder/getLimitOrderSwapAmounts, Sourcify 42161 Factory
//!   0x3564…8af4): лоты sizeTick, цена мейкера, деления точные (FullMath.mulDiv требует нулевой остаток), без комиссии;
//!   покупка базы за котируемую — залог priceBase·лоты·priceMultiplier ≤ входа (выбор лотов и цены — fill_lighter_bid);
//! - Mangrove v2.0.1 (MgvOfferTaking.sol execute L505-L528, payTakerMinusFees L811-L823): оффер целиком, если wants ≤
//!   остатка, иначе outboundFromInbound(tick, остаток); комиссия стороны — fee/10000 с суммы выхода вниз; газ — сумма
//!   (gasreq + offer_gasbase) пройденных офферов; не больше maxRecursionDepth офферов.
//!
//! Кто вызывает: quote/levels_pricing.rs.
use alloy_primitives::U256;

use crate::core::types::book_levels::{Level, LevelBook, Rule};

/// Взятое с уровня: индекс уровня, вход, выход, raw (Clober).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Take {
    pub level: usize,
    pub gave: U256,
    pub got: U256,
    pub raw: u64,
}

/// Итог точного входа: потрачено, получено (за комиссией), комиссия (в монете выхода), газ офферов, взятые уровни.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fill {
    pub spent: U256,
    pub received: U256,
    pub fee: U256,
    pub gas: u64,
    pub takes: Vec<Take>,
    /// Книги хватило: неистраченный вход меньше шага (лота, цены лота) — модуль вернёт его. Нет — уровни кончились.
    pub whole: bool,
}

const E18: u64 = 1_000_000_000_000_000_000;
/// Clober: _FEE_PRECISION (OrderBook.sol L35). Mangrove: делитель комиссии 10_000 (payTakerMinusFees).
const CLOBER_FEE: u64 = 1_000_000;
const MGV_FEE: u64 = 10_000;
/// Mangrove: MAX_SAFE_VOLUME = 2^127 − 1 (Constants.sol).
fn mgv_max() -> U256 {
    (U256::from(1u8) << 127usize) - U256::from(1u8)
}

fn ceil_div(a: U256, b: U256) -> Option<U256> {
    if b.is_zero() {
        return None;
    }
    Some(a / b + U256::from(u8::from(!(a % b).is_zero())))
}

/// Уровень Clober целиком по raw и цене: rawToQuote и rawToBase — выход вниз, вход базы вверх (OrderBook.sol L638-L653).
/// Принимает: правило, вход ли котируемая (asks), raw, цену. None — не Clober, цена 0, переполнение. Ошибок нет.
pub fn clober_level(rule: &Rule, input_quote: bool, raw: u64, price: U256) -> Option<Level> {
    let Rule::Clober { quote: q, quote_unit, comp, .. } = rule else { return None };
    let cash = U256::from(raw).checked_mul(*quote_unit)?;
    let num = cash.checked_mul(U256::from(E18))?.checked_mul(comp[*q])?;
    let den = comp[1 - q].checked_mul(price)?;
    let (in_full, out_avail) = if input_quote { (cash, num.checked_div(den)?) } else { (ceil_div(num, den)?, cash) };
    Some(Level { out_avail, in_full, gas: 0, tick: 0, raw, price })
}

/// Точный вход `amount` монеты tokens[i]. None — сторона пуста, сумма вне пределов контракта или книга противоречива.
pub fn fill(b: &LevelBook, i: usize, amount: U256) -> Option<Fill> {
    let f = match &b.rule {
        Rule::Clober { quote, quote_unit, comp, taker_fee } => clober(b, i, amount, *quote, *quote_unit, *comp, *taker_fee),
        Rule::Lighter { base, size_tick, .. } if i == *base => lighter_ask(b, i, amount, *size_tick),
        Rule::Lighter { size_tick, price_mult, .. } => lighter_bid(b, i, amount, *size_tick, *price_mult),
        Rule::Mangrove { max_offers, fee_bps, .. } => mangrove(b, i, amount, *max_offers, fee_bps[i]),
    }?;
    (!f.takes.is_empty() && !f.received.is_zero()).then_some(f)
}

fn clober(b: &LevelBook, i: usize, amount: U256, q: usize, qu: U256, comp: [U256; 2], fee: u32) -> Option<Fill> {
    let (base, e18) = (1 - q, U256::from(E18));
    let (mut rem, mut spent, mut out, mut takes) = (amount, U256::ZERO, U256::ZERO, Vec::new());
    // baseToRaw / quoteToRaw вниз; raw больше uint64 — контракт откатывает (OVERFLOW_UNDERFLOW).
    let lots = |rem: U256, price: U256| {
        if i == q { rem.checked_div(qu) } else { rem.checked_mul(price)?.checked_mul(comp[base])?.checked_div(e18 * comp[q] * qu) }
    };
    let mut whole = false;
    for (k, l) in b.sides[i].iter().enumerate() {
        let raw_rem = lots(rem, l.price)?;
        if raw_rem > U256::from(u64::MAX) {
            return None;
        }
        whole = raw_rem <= U256::from(l.raw);
        let take = U256::from(l.raw).min(raw_rem);
        if take.is_zero() {
            break;
        }
        let num = qu.checked_mul(take)?.checked_mul(e18)?.checked_mul(comp[q])?;
        let den = comp[base].checked_mul(l.price)?;
        let (gave, got) = if i == q { (take * qu, num / den) } else { (ceil_div(num, den)?, take * qu) };
        rem = rem.saturating_sub(gave);
        spent += gave;
        out += got;
        takes.push(Take { level: k, gave, got, raw: take.to::<u64>() });
    }
    let fee = ceil_div(out * U256::from(fee), U256::from(CLOBER_FEE))?;
    Some(Fill { spent, received: out.checked_sub(fee)?, fee, gas: 0, takes, whole })
}

fn lighter_ask(b: &LevelBook, i: usize, amount: U256, st: U256) -> Option<Fill> {
    let lots = amount / st;
    if lots.is_zero() || lots > U256::from(u64::MAX) {
        return None;
    }
    let (mut rem, mut out, mut takes) = (lots * st, U256::ZERO, Vec::new());
    for (k, l) in b.sides[i].iter().enumerate() {
        let s0 = rem.min(l.in_full);
        if s0.is_zero() {
            break;
        }
        let p = s0 * l.out_avail;
        if !(p % l.in_full).is_zero() {
            return None;
        }
        takes.push(Take { level: k, gave: s0, got: p / l.in_full, raw: 0 });
        out += p / l.in_full;
        rem -= s0;
    }
    Some(Fill { spent: lots * st - rem, received: out, fee: U256::ZERO, gas: 0, takes, whole: rem.is_zero() })
}

/// Покупка базы: для каждого префикса уровней до k (цена мейкера p_k в единицах priceBase) — лотов
/// min(всего лотов до k, вход / (p_k · priceMultiplier)); берётся наибольшее (при равенстве — меньшая цена). Тот же выбор
/// делает LighterV1Module.sol plan().
fn lighter_bid(b: &LevelBook, i: usize, amount: U256, st: U256, pm: U256) -> Option<Fill> {
    let (mut cum, mut best, mut last) = (U256::ZERO, (U256::ZERO, U256::ZERO, false), U256::ZERO);
    for l in &b.sides[i] {
        let den = l.out_avail * pm;
        if den.is_zero() || !(l.in_full * st % den).is_zero() || !(l.out_avail % st).is_zero() {
            return None;
        }
        let p = l.in_full * st / den;
        if p.is_zero() || p < last {
            return None;
        }
        last = p;
        // Лотов до уровня включительно и лотов на весь вход по его цене (залог priceBase): исполнимо меньшее.
        let (upto, cap) = (cum + l.out_avail / st, amount / (p * pm));
        let n = upto.min(cap);
        if n > cum && n > best.0 {
            best = (n, p, cap <= upto);
        }
        cum += l.out_avail / st;
    }
    let (n, p, whole) = best;
    if n.is_zero() || n > U256::from(u64::MAX) || p > U256::from(u64::MAX) {
        return None;
    }
    let (mut rem, mut spent, mut takes) = (n * st, U256::ZERO, Vec::new());
    for (k, l) in b.sides[i].iter().enumerate() {
        let s0 = rem.min(l.out_avail);
        if s0.is_zero() {
            break;
        }
        let s1 = s0 * l.in_full / l.out_avail;
        takes.push(Take { level: k, gave: s1, got: s0, raw: 0 });
        spent += s1;
        rem -= s0;
    }
    Some(Fill { spent, received: n * st, fee: U256::ZERO, gas: 0, takes, whole })
}

fn mangrove(b: &LevelBook, i: usize, amount: U256, max_offers: u32, fee_bps: u32) -> Option<Fill> {
    if amount > mgv_max() {
        return None;
    }
    let (mut rem, mut out, mut gas, mut takes) = (amount, U256::ZERO, 0u64, Vec::new());
    for (k, l) in b.sides[i].iter().enumerate().take(max_offers as usize) {
        if rem.is_zero() {
            break;
        }
        let (gave, got) = if l.in_full <= rem { (l.in_full, l.out_avail) } else { (rem, super::levels_tick::outbound(l.tick, rem)?) };
        rem -= gave;
        out += got;
        gas = gas.saturating_add(l.gas);
        takes.push(Take { level: k, gave, got, raw: 0 });
    }
    let fee = out * U256::from(fee_bps) / U256::from(MGV_FEE);
    Some(Fill { spent: amount - rem, received: out - fee, fee, gas, takes, whole: rem.is_zero() })
}
