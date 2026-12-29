//! Файл: core/deep_book_rows.rs
//! Что делает: решение 751 — счёт по строкам стакана без памяти и сети: сколько монет, сколько строк нужно, какая ступень следующая,
//! годен ли снимок рядом с потоком.
//! Кто вызывает: core/deep_book.rs, core/deep_book_mem.rs. От чего зависит: gateway (deep_book, frozen), core/types.
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::OrderBook;
use crate::gateway::frozen::{QuoteSnapshot, walk};

/// Сколько монет в строках покупателей. Ошибок нет.
pub(super) fn coins(b: &OrderBook) -> Decimal {
    b.bids.iter().map(|l| l.qty).sum()
}

/// Сколько строк нужно на количество. None — не хватает. Ошибок нет.
pub(super) fn rows_for(b: &OrderBook, qty: Decimal) -> Option<usize> {
    let mut left = qty;
    let i = b.bids.iter().position(|l| {
        left -= l.qty;
        left <= Decimal::ZERO
    });
    i.map(|i| i + 1)
}

/// Следующая ступень, если снимка не хватает, а стакан в нём не весь. Ошибок нет.
pub(super) fn next(s: &QuoteSnapshot, steps: &[u32], qty: Decimal) -> Option<u32> {
    let a = s.asked().filter(|a| !a.whole)?;
    let short = rows_for(s.book()?, qty).is_none();
    steps.iter().copied().find(|r| short && *r > a.rows)
}

/// Снимок не лучше того, что видно сейчас: новых кадров потока после запроса не было, либо монеты видимой части дают по потоку не
/// меньше, чем по снимку. Ошибок нет.
pub(super) fn good(s: &QuoteSnapshot, seen: DateTime<Utc>, first: &OrderBook) -> bool {
    let visible = coins(first);
    first.received_at <= seen
        || s.book().is_some_and(|b| {
            let (now, then) = (walk(&first.bids, visible), walk(&b.bids, visible));
            now.0 <= then.0 && now.1 >= then.1
        })
}
