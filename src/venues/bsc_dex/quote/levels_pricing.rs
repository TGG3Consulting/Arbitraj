//! Файл: venues/bsc_dex/quote/levels_pricing.rs
//! Что делает: решение 585 ч. 4 (группа 1, design-newfam.md §4) — расчёт по книге уровней PoolState::Levels (Clober V1,
//! Lighter V1, Mangrove) для всех точек котировки: точный вход и точный выход (наименьший вход, дающий выход, — тот
//! же исполнимый точный вход, levels_fill.rs), состояние после обмена, глубина в полосе, спот, верхний курс, газ
//! офферов шага (gas_of — для quote/step_gas.rs). Исполнение — только точным входом (модуль шага BALANCER), поэтому
//! точный выход считается как вход, которым он будет исполнен.
//! Кто вызывает: quote/{pool_quote, pool_after, depth_band, spot, bound_rate, emptiness, steps, market_fees,
//! step_gas}.rs, check/{emitter, probe_exec}.rs.
use alloy_primitives::{Address, B256, U256, U512};

use super::super::math::swap_cl::Swapped;
use super::levels_fill::{Fill, clober_level, fill};
use crate::core::types::book_levels::{LevelBook, Rule};

/// Итог: потрачено, получено, исполнено ли целиком (точный вход — весь вход; точный выход — не меньше нужного).
pub struct Quote {
    pub fill: Fill,
    pub complete: bool,
}

/// Расчёт обмена. Принимает: книгу, монету входа, точный вход/выход, сумму. None — монета не из пары или нечем
/// исполнить. Ошибок нет.
pub fn quote(b: &LevelBook, token_in: Address, exact_in: bool, amount: U256) -> Option<Quote> {
    let i = b.side(token_in)?;
    if exact_in {
        let f = fill(b, i, amount)?;
        let complete = f.whole;
        return Some(Quote { fill: f, complete });
    }
    // Наименьший вход x с выходом ≥ amount: выход точного входа не убывает по x (уровни по цене, лоты вниз).
    let cap = whole_side(b, i)?;
    let top = fill(b, i, cap)?;
    if top.received < amount {
        return Some(Quote { fill: top, complete: false });
    }
    let (mut lo, mut hi) = (U256::from(1u8), cap);
    while lo < hi {
        let mid = lo + (hi - lo) / U256::from(2u8);
        if fill(b, i, mid).is_some_and(|f| f.received >= amount) { hi = mid } else { lo = mid + U256::from(1u8) }
    }
    fill(b, i, lo).map(|f| Quote { fill: f, complete: true })
}

/// Вход, которого хватает на всю сторону: сумма входов уровней; у покупки Lighter — залог по цене каждого уровня за все
/// лоты до него (модуль ставит одну цену на весь вход). None — переполнение, уровень без выхода. Ошибок нет.
fn whole_side(b: &LevelBook, i: usize) -> Option<U256> {
    let (mut sum, mut out, mut pledge) = (U256::ZERO, U256::ZERO, U256::ZERO);
    for l in &b.sides[i] {
        sum = sum.checked_add(l.in_full)?;
        out = out.checked_add(l.out_avail)?;
        pledge = pledge.max(out.checked_mul(l.in_full)?.checked_div(l.out_avail)?.checked_add(U256::from(1u8))?);
    }
    Some(if matches!(b.rule, Rule::Lighter { base, .. } if base != i) { sum.max(pledge) } else { sum })
}

/// Обмен для pool_quote.rs (Swapped общего расчёта). None — нечем исполнить. Ошибок нет.
pub fn swapped(b: &LevelBook, token_in: Address, exact_in: bool, amount: U256) -> Option<Swapped> {
    quote(b, token_in, exact_in, amount).map(|q| Swapped { amount_in: q.fill.spent, amount_out: q.fill.received, complete: q.complete })
}

/// Точный вход и книга после него для pool_after.rs. None — нечем исполнить или взятое не сходится. Ошибок нет.
pub fn swapped_after(b: &LevelBook, token_in: Address, amount: U256) -> Option<(Swapped, LevelBook)> {
    let q = quote(b, token_in, true, amount)?;
    let next = after(b, token_in, &q.fill)?;
    Some((Swapped { amount_in: q.fill.spent, amount_out: q.fill.received, complete: q.complete }, next))
}

/// Книга после точного входа `f` (Mangrove удаляет взятый оффер целиком — MgvOfferTaking.sol dirtyDeleteOffer; Clober
/// и Lighter уменьшают уровень). None — взятое не сходится с книгой. Ошибок нет.
pub fn after(b: &LevelBook, token_in: Address, f: &Fill) -> Option<LevelBook> {
    let i = b.side(token_in)?;
    let mut next = b.clone();
    let mangrove = matches!(b.rule, Rule::Mangrove { .. });
    for t in &f.takes {
        let l = next.sides[i].get_mut(t.level)?;
        if mangrove {
            l.out_avail = U256::ZERO;
            continue;
        }
        if let Rule::Clober { quote, .. } = b.rule {
            // Остаток Clober — в raw: вход и выход уровня считаются от него заново (округления контракта).
            *l = clober_level(&b.rule, i == quote, l.raw.checked_sub(t.raw)?, l.price)?;
            continue;
        }
        l.out_avail = l.out_avail.checked_sub(t.got)?;
        l.in_full = l.in_full.checked_sub(t.gave)?;
    }
    next.sides[i].retain(|l| !l.out_avail.is_zero() && !l.in_full.is_zero());
    Some(next)
}

/// Глубина стороны в полосе `band / scale` от лучшего уровня (как rubicon::Book::depth_in_band): покупка — сумма
/// входа уровней в полосе, продажа — сумма выхода. None — монета не из пары или неверная полоса. Ошибок нет.
pub fn depth_in_band(b: &LevelBook, token_in: Address, buy: bool, band: u64, scale: u64) -> Option<U256> {
    let i = b.side(token_in)?;
    let Some(best) = b.sides[i].first() else { return Some(U256::ZERO) };
    if scale == 0 || band >= scale {
        return None;
    }
    let mut cash = U256::ZERO;
    for l in &b.sides[i] {
        let ask = U512::from(l.in_full) * U512::from(best.out_avail);
        let reference = U512::from(best.in_full) * U512::from(l.out_avail);
        let inside = if buy {
            ask * U512::from(scale) <= reference * (U512::from(scale) + U512::from(band))
        } else {
            ask * U512::from(scale - band) <= reference * U512::from(scale)
        };
        if inside {
            cash = cash.checked_add(if buy { l.in_full } else { l.out_avail })?;
        }
    }
    Some(cash)
}

/// Лучший уровень стороны входа `coin`: (вход за весь уровень, выход уровня). None — пусто. Ошибок нет.
pub fn best(b: &LevelBook, coin: Address) -> Option<(U256, U256)> {
    let l = b.sides[b.side(coin)?].first()?;
    Some((l.in_full, l.out_avail))
}

/// Весь выход стороны входа `token_in` (верхняя граница выхода). None — переполнение. Ошибок нет.
pub fn total_out(b: &LevelBook, token_in: Address) -> Option<U256> {
    b.sides[b.side(token_in)?].iter().try_fold(U256::ZERO, |s, l| s.checked_add(l.out_avail))
}

/// Газ офферов шага (Mangrove — сумма gasreq + offer_gasbase пройденных офферов; Clober / Lighter — 0). Без суммы или
/// когда сумма не исполнима — газ лучшего оффера (меньше точного газа любого непустого обмена не бывает). Ошибок нет.
pub fn gas_of(b: &LevelBook, token_in: Address, amount: Option<U256>) -> u64 {
    let Some(i) = b.side(token_in) else { return 0 };
    amount
        .and_then(|a| fill(b, i, a))
        .map(|f| f.gas)
        .unwrap_or_else(|| b.sides[i].first().map_or(0, |l| l.gas))
}

/// Комиссия обмена в монете выхода (Clober — takerFee, Mangrove — fee стороны, Lighter — 0) для точного входа `spent`
/// с выходом `received`. None — расчёт не совпал. Ошибок нет.
/// Покупка (точный выход) считалась наименьшим входом — второй кандидат тот же расчёт по выходу.
pub fn fee_of(b: &LevelBook, token_in: Address, spent: U256, received: U256) -> Option<U256> {
    let direct = fill(b, b.side(token_in)?, spent).filter(|f| f.received == received);
    direct
        .or_else(|| quote(b, token_in, false, received).map(|q| q.fill).filter(|f| f.received == received && f.spent == spent))
        .map(|f| f.fee)
}

/// poolId шага BALANCER модуля книги: Clober / Lighter — адрес рынка (младшие 160 бит); Mangrove — tickSpacing рынка
/// (монеты — assetIn / assetOut шага, ядро — неизменяемое поле модуля). Ошибок нет.
pub fn pool_id(b: &LevelBook) -> B256 {
    match &b.rule {
        Rule::Mangrove { tick_spacing, .. } => B256::from(tick_spacing.to_be_bytes::<32>()),
        _ => b.market.into_word(),
    }
}
