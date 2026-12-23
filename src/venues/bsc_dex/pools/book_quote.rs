//! Файл: venues/bsc_dex/pools/book_quote.rs
//! Что делает: решение 585 ч. 4 (группа 1) — сверка книги ончейн с квотером своим вызовом на блоке (quote/quoter.rs
//! out_at → сюда; её зовут периодическая сверка check/quoter_compare.rs и предпроверка exec/precheck.rs). Два
//! запроса, два последовательных шага: заголовок блока (nami::block), затем eth_call; всё постоянное (рынок, quoteUnit, tickSpacing, id книги) — из состояния пула (Rule):
//! - Clober V1: view-квотер рынка getExpectedAmount (OrderBook.sol L179-L235): вход котируемой — bid | expendInput,
//!   rawAmount = вход / quoteUnit, предел 0xFFFF; вход базы — ask | expendInput, baseAmount = вход, предел 0; ответ —
//!   выход за комиссией;
//! - Mangrove: MgvReader.simulateMarketOrderByVolume(OLKey(выход, вход, tickSpacing), 0, вход, false) — последняя строка
//!   VolumeData (totalGot за комиссией, mangrove-core v2.0.1 MgvReader.sol L381-L470);
//! - Lighter V1: view-квотера у протокола нет — Router.getLimitOrders(id) на блоке (OrderBook.sol L641-L680) и тот же
//!   расчёт по правилу Rule::Lighter: сверяет свежесть заявок, но НЕ независима от нашей математики. Математика
//!   против модуля — 4 случая записи (tests/arbitrum_books_sim.rs).
//!
//! Кто вызывает: quote/quoter.rs (out_at).
//! От чего зависит: book_read.rs, clober_v1.rs, mangrove.rs, lighter_v1.rs, quote/levels_pricing.rs.
//! Настройки: dex.quoter [DEX] (MgvReader / Router Lighter).
use alloy_primitives::{Address, U256};

use crate::core::types::{PoolState, book_levels::Rule};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::registry::Entry;

/// Что делает: выход квотера книги на точный вход (см. шапку). Принимает: пул, монету входа, сумму, блок (hex или
/// «latest»). Возвращает: выход. Ошибки: NotApplicable (не книга, монета не из пары, сумма вне пределов контракта),
/// NotConfigured (dex.quoter), узел (откат — его текст), BadResponse.
pub(in crate::venues::bsc_dex) async fn out_at(ctx: &Ctx, e: &Entry, token_in: Address, amount: U256, block: &str) -> GatewayResult<U256> {
    let PoolState::Levels(book) = &e.pool.state else {
        return Err(ctx.err(ErrorCode::NotApplicable, "Книга заявок: состояние пула не книга"));
    };
    let i = book.side(token_in).ok_or_else(|| ctx.err(ErrorCode::NotApplicable, "Книга заявок: монета не из пары"))?;
    let at = super::nami::block(ctx, block).await?;
    match &book.rule {
        Rule::Clober { quote, quote_unit, .. } => {
            let call = if i == *quote {
                let raw = u64::try_from(amount / quote_unit).map_err(|_| ctx.err(ErrorCode::NotApplicable, "Clober V1: сумма больше uint64 лотов"))?;
                super::clober_v1::expected(u16::MAX, raw, U256::ZERO, 3)
            } else {
                super::clober_v1::expected(0, 0, amount, 2)
            };
            Ok(super::book_read::one(ctx, &at, book.market, call).await?._1)
        }
        Rule::Mangrove { tick_spacing, .. } => {
            let reader = ctx.dex_addr("dex.quoter", e.family.id)?;
            super::mangrove::simulate(ctx, reader, (book.tokens[1 - i], token_in, *tick_spacing), amount, &at).await
        }
        Rule::Lighter { base, book_id, .. } => {
            let router = ctx.dex_addr("dex.quoter", e.family.id)?;
            let mut fresh = (**book).clone();
            fresh.sides = super::lighter_v1::orders(ctx, router, *book_id, *base, &at).await?;
            let q = super::super::quote::levels_pricing::quote(&fresh, token_in, true, amount);
            q.map(|q| q.fill.received).ok_or_else(|| ctx.err(ErrorCode::NoRoute, "Lighter V1: книга не исполняет сумму"))
        }
    }
}
