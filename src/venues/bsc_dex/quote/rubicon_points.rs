//! Файл: venues/bsc_dex/quote/rubicon_points.rs
//! Что делает: книга Rubicon Classic в точках котировки: спот, обмен, книга после обмена, предел выхода, глубина в
//! полосе; и событие исполнения своего рынка (проба). Вынесено из spot, pool_quote, pool_after, bound_rate, depth_band,
//! check/emitter (Н9, решение 585 ч. 4); расчёт прежний — core/types/rubicon.rs.
//! Кто вызывает: перечисленные файлы. От чего зависит: core/types/rubicon.rs, exec/rubicon_wallet.rs. Настроек нет.
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, U256, keccak256};

use crate::core::types::rubicon::Book;

use super::super::check::simulate::SimLog;
use super::super::exec::rubicon_wallet::IBookWallet;
use super::super::math::full_math::mul_div;
use super::super::math::swap_cl::Swapped;

/// Монеты `coin` на сумму `amount` встречной по лучшей заявке. None — заявок нет. Ошибок нет.
pub(super) fn spot(book: &Book, coin: Address, amount: U256) -> Option<U256> {
    let i = book.tokens.iter().position(|&token| token == coin)?;
    let best = book.offers[i].first()?;
    mul_div(amount, U256::from(best.requested), U256::from(best.available))
}

/// Обмен по книге. None — заявок не хватает. Ошибок нет.
pub(super) fn swapped(book: &Book, token_in: Address, exact_in: bool, amount: U256) -> Option<Swapped> {
    let fill = book.plan(token_in, exact_in, amount)?;
    Some(Swapped { amount_in: fill.spent, amount_out: fill.received, complete: fill.complete })
}

/// Обмен точного входа и книга после него. Ошибки: причина текстом.
pub(super) fn after(book: &Book, token_in: Address, amount: U256) -> Result<(Swapped, Book), &'static str> {
    let p = book.plan(token_in, true, amount).ok_or("Rubicon Classic: недостаточно открытых заявок")?;
    let next = book.after(token_in, &p).ok_or("Rubicon Classic: недостоверный остаток заявки")?;
    Ok((Swapped { amount_in: p.spent, amount_out: p.received, complete: p.complete }, next))
}

/// Весь объём заявок стороны `i` — верх выхода. Ошибки: переполнение.
pub(super) fn total(book: &Book, i: usize) -> Result<U256, &'static str> {
    let add = |v: U256, o: &crate::core::types::rubicon::Offer| v.checked_add(U256::from(o.available));
    book.offers[i].iter().try_fold(U256::ZERO, add).ok_or("Rubicon Classic: переполнение суммарного объёма")
}

/// Глубина стороны в полосе цены (значение, точная ли). Ошибки: причина текстом.
pub(super) fn band(book: &Book, token_in: Address, buy: bool, (band, scale): (u64, u64)) -> Result<(U256, bool), String> {
    let value = book.depth_in_band(token_in, buy, band, scale);
    value.map(|v| (v, true)).ok_or_else(|| "Rubicon Classic: некорректная глубина книги".into())
}

/// Лог — исполнение заявки на рынке книги (сверка пробы). Ошибок нет.
pub(in crate::venues::bsc_dex) fn taken(book: &Book, log: &SimLog) -> bool {
    let pair = |i: usize, sell: &Address| keccak256([sell.as_slice(), book.tokens[1 - i].as_slice()].concat());
    log.address == book.market
        && log.topics.first() == Some(&IBookWallet::emitTake::SIGNATURE_HASH)
        && book.tokens.iter().enumerate().any(|(i, sell)| log.topics.get(2) == Some(&pair(i, sell)))
}
