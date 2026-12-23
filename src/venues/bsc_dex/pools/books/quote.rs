//! Файл: venues/bsc_dex/pools/books/quote.rs
//! Что делает: решение 585 ч. 4 (группа 1) — квотер книг ончейн: вызов и разбор ответа (quote/market_selection.rs
//! order_book_quoter). Один и тот же вызов у сверки и предпроверки (quote/quoter.rs out_at — один eth_call на блоке), пробы
//! налога (check/probe.rs — в той же симуляции) и хвоста сухой сделки. Постоянное рынка — из состояния пула (Rule):
//! - Clober V1: view-квотер рынка getExpectedAmount (OrderBook.sol L179-L235): вход котируемой — bid | expendInput,
//!   rawAmount = вход / quoteUnit, предел 0xFFFF; вход базы — ask | expendInput, baseAmount = вход, предел 0; ответ —
//!   выход за комиссией;
//! - Mangrove: MgvReader.simulateMarketOrderByVolume(OLKey(выход, вход, tickSpacing), 0, вход, false) — последняя строка
//!   VolumeData (totalGot за комиссией, mangrove-core v2.0.1 MgvReader.sol L381-L470);
//! - Lighter V1: view-квотера у протокола нет — Router.getLimitOrders(id) (OrderBook.sol L641-L680) и тот же расчёт по
//!   правилу Rule::Lighter: сверяет свежесть заявок, но НЕ независим от нашей математики. Математика против обмена
//!   модуля — tests/arbitrum_books_{scene,sim}.rs.
//!
//! Кто вызывает: quote/market_selection.rs (request, payout), check/probe_calls.rs (refused).
//! От чего зависит: clober_v1.rs, mangrove.rs, lighter_v1.rs, quote/levels_pricing.rs.
//! Настройки: dex.quoter [DEX] (MgvReader / Router Lighter).
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::core::types::PoolState;
use crate::core::types::book_levels::{LevelBook, Rule};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::super::check::simulate::CallResult;
use super::super::super::ctx::Ctx;
use super::super::registry::Entry;

/// Адрес и данные квотера на точный вход (см. шапку). Ошибки: NotApplicable (не книга, монета не из пары, сумма вне
/// пределов контракта), NotConfigured (dex.quoter).
pub(in crate::venues::bsc_dex) fn request(ctx: &Ctx, e: &Entry, token_in: Address, amount: U256) -> GatewayResult<(Address, Bytes)> {
    let PoolState::Levels(book) = &e.pool.state else {
        return Err(ctx.err(ErrorCode::NotApplicable, "Книга заявок: состояние пула не книга"));
    };
    let i = book.side(token_in).ok_or_else(|| ctx.err(ErrorCode::NotApplicable, "Книга заявок: монета не из пары"))?;
    let reader = || ctx.dex_addr("dex.quoter", e.family.id);
    let (to, data) = match &book.rule {
        Rule::Clober { quote, quote_unit, .. } => {
            let call = if i == *quote {
                let raw = u64::try_from(amount / quote_unit).map_err(|_| ctx.err(ErrorCode::NotApplicable, "Clober V1: сумма больше uint64 лотов"))?;
                super::clober_v1::expected(u16::MAX, raw, U256::ZERO, 3)
            } else {
                super::clober_v1::expected(0, 0, amount, 2)
            };
            (book.market, call.abi_encode())
        }
        Rule::Mangrove { tick_spacing, .. } => (reader()?, super::mangrove::ask((book.tokens[1 - i], token_in, *tick_spacing), amount)),
        Rule::Lighter { book_id, .. } => (reader()?, super::lighter_v1::ask(*book_id)),
    };
    Ok((to, data.into()))
}

/// Выход из ответа request. None — ответ не по ABI или книга сумму не исполняет. Ошибок нет.
pub(in crate::venues::bsc_dex) fn payout(e: &Entry, token_in: Address, amount: U256, raw: &[u8]) -> Option<U256> {
    let PoolState::Levels(book) = &e.pool.state else { return None };
    match &book.rule {
        Rule::Clober { .. } => super::clober_v1::payout(raw),
        Rule::Mangrove { .. } => super::mangrove::payout(raw),
        Rule::Lighter { base, .. } => {
            let sides = super::lighter_v1::sides(raw, *base)?;
            let fresh = LevelBook { market: book.market, tokens: book.tokens, sides, rule: book.rule.clone() };
            super::super::super::quote::levels_pricing::quote(&fresh, token_in, true, amount).map(|q| q.fill.received)
        }
    }
}

/// Квотер книги отказал на продажу `amount` монеты пробы (меньше шага, книга пуста): откат обмена — свойство книги, а не
/// монеты. Ошибок нет.
pub(in crate::venues::bsc_dex) fn refused(e: &Entry, amount: U256, quote: &CallResult) -> bool {
    let none = || payout(e, e.coin, amount, &quote.return_data).is_none_or(|x| x.is_zero());
    e.family.variant.book_levels() && (!quote.ok() || none())
}
