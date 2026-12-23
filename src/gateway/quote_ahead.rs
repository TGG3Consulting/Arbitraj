//! Файл: gateway/quote_ahead.rs
//! Что делает: решение 594 — стык «котировка после чужих продаж»: свои идущие сделки ДРУГИХ монет, которые на той же
//! площадке продадут раньше нас (AheadSell), и причины отказа «после них наш обмен не исполним» (EDGE, SHORT). Ядро
//! собирает список (core/ride_cross.rs), площадка считает сдвиг цены по пулам в памяти (контракт quote_after,
//! venues/bsc_dex/quote/after.rs) — без единого запроса к узлу: метод синхронный.
//! Кто вызывает: gateway/contract.rs (quote_after), core/ride_cross.rs, venues/bsc_dex/quote/after.rs.
//! От чего зависит: core/types (Asset, DexRoute), rust_decimal.
//! Настройки: нет.

use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{Asset, DexRoute};

/// Продажа своей идущей сделки другой монеты, которая пройдёт на площадке раньше нашей.
#[derive(Debug, Clone, PartialEq)]
pub struct AheadSell {
    /// ID сделки (порядок учёта и тексты).
    pub deal: String,
    /// Монета той сделки.
    pub asset: Asset,
    /// Сколько монет она ещё продаст на площадке (или уже продала, а пулы в памяти этого ещё не показали).
    pub qty: Decimal,
    /// Маршрут её продажи (план сделки или запрос ордера).
    pub route: Arc<DexRoute>,
}

/// Причина NoRoute quote_after: наш обмен после чужих вышел за прочитанную карту тиков / бинов — глубже данных нет.
pub const EDGE: &str = "край прочитанной карты тиков";

/// Причина NoRoute quote_after: пулу не хватает ликвидности на наш обмен после чужих.
pub const SHORT: &str = "не хватает ликвидности";
