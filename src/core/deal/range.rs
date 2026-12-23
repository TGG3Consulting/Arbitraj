//! Файл: core/deal/range.rs
//! Что делает: решение 268 — отметки сделки «цена ордера вне диапазона биржи» (вынесено из deal.rs дословно, решение 587:
//! размер файла).
//! Кто вызывает: deal.rs (Deal.range, методы range_market / range_stuck / mark_range_*).
//! От чего зависит: core/types.
//! Настройки: нет.

use serde::{Deserialize, Serialize};

use crate::core::types::VenueId;

/// Решение 268: отметки сделки после отказа продажи «цена ордера вне диапазона биржи» (core/sell_range.rs).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RangeMarks {
    /// Биржи, на которых в этой сделке уже отправлен РЫНОЧНЫЙ ордер продажи (core/sell_range_run.rs) — на площадке
    /// автоматически не больше одного; после перегона на другую биржу там своя попытка.
    #[serde(default)]
    pub market: Vec<VenueId>,
    /// Биржи, на которых обычная продажа после отказа оказалась невыгодной и сделка ушла в режим застрявшей монеты, —
    /// не больше одного раза на площадку (второго круга режима из-за коридора нет).
    #[serde(default)]
    pub stuck: Vec<VenueId>,
}
