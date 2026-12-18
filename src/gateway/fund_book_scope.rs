//! Файл: gateway/fund_book_scope.rs
//! Что делает: чей перевод (решение 577) — ключ сделки и резерв других для адаптера, без изменения контракта Venue:
//! ядро оборачивает вывод (core/transfers.rs) и зачисление на торговый (core/transfer_credit.rs) в scope, адаптер
//! читает current(). Ключа нет — ручной перевод без сделки (ключ «m<мс>», запись закрывается после успеха).
//! По образцу settlement_intent::scope (его не трогаем).
//! Кто вызывает: core/transfers.rs, core/transfer_credit.rs (scope); fund_book_run.rs и адаптеры (current, key).
//! От чего зависит: fund_book_types.rs, tokio task_local, chrono.
//! Настройки: нет.

use std::future::Future;

use rust_decimal::Decimal;

use super::fund_book_types::Key;

/// Владелец денег операции и резерв возвратов ДРУГИХ сделок на этой бирже (core/cash_return_hold.rs held_except).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub relay: String,
    pub reserved: Decimal,
}

tokio::task_local! { static SCOPE: Scope; }

/// Выполняет будущее с владельцем денег. Принимает: владельца, будущее. Возвращает: его итог. Ошибок нет.
pub async fn scope<T>(s: Scope, f: impl Future<Output = T>) -> T {
    SCOPE.scope(s, f).await
}

/// Владелец денег текущей операции. Возвращает: Scope или None (ручной перевод). Ошибок нет.
pub fn current() -> Option<Scope> {
    SCOPE.try_with(Clone::clone).ok()
}

/// Ключ книги операции на бирже по монете: владелец из scope или «m<мс>» (ручной). Ошибок нет.
pub fn key(venue: &str, ticker: &str) -> Key {
    let relay = current().map_or_else(
        || format!("m{}", chrono::Utc::now().timestamp_millis()),
        |s| s.relay,
    );
    Key { relay, venue: venue.into(), ticker: ticker.into() }
}

/// Резерв других сделок из scope (0 — нет scope). Ошибок нет.
pub fn reserved() -> Decimal {
    current().map_or(Decimal::ZERO, |s| s.reserved)
}
