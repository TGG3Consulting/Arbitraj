//! Файл: gateway/contract_types.rs
//! Что делает: типы ответов контракта адаптера — ConnectionCheck (кнопка «Проверить подключение») и SymbolRead (решение
//! 561, итог symbol() токена). Перенесены из gateway/contract.rs дословно (решение 579, этап 3, Н9: contract.rs нетто
//! ≤ 0 строк); contract.rs их реэкспортирует — пути `gateway::contract::{ConnectionCheck, SymbolRead}` прежние.
//! Кто вызывает: gateway/contract.rs (Venue), адаптеры, ядро, интерфейс.
//! Решение 685: WithdrawClosed — ответ withdraw_closed.
//! Решение 622 (Н9): и no_dexdex — ответ «не применимо» по умолчанию, дословно.
//! От чего зависит: serde, gateway/errors.rs, core/types.
//! Настройки: нет.

use serde::{Deserialize, Serialize};

use crate::core::types::VenueId;

use super::errors::{ErrorCode, GatewayError};

/// Результат кнопки «Проверить подключение».
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionCheck {
    /// true — «Подключено».
    pub ok: bool,
    /// Точная причина сбоя или краткое описание успеха (например, права ключа).
    pub details: String,
}

/// Решение 685: площадка закрыла вывод нашего аккаунта до известного срока (частота запросов).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WithdrawClosed {
    /// Сколько ещё закрыт, по монотонному времени адаптера.
    pub left: std::time::Duration,
    /// С каким шагом отправлять ждавшие выводы: быстрее площадка закроет вывод снова.
    pub gap: std::time::Duration,
}

/// Решение 561: итог symbol() одного токена (EIP-20: symbol — OPTIONAL, https://eips.ethereum.org/EIPS/eip-20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolRead {
    /// Строка по ABI `string`.
    Symbol(String),
    /// Ответ есть, но не строка (откат, bytes32, пусто) — символа у токена нет; повторять не нужно.
    NotString(String),
    /// Узел не ответил на этот вызов — повторить позже.
    NodeFailed(String),
}

/// Решения 563, 566, 571: ответ «не применимо» для объявлений DEX ↔ DEX без бирж у площадки, которая их не реализует.
/// Принимает: id площадки. Возвращает: ошибку NotApplicable.
pub(super) fn no_dexdex(venue: VenueId) -> GatewayError {
    GatewayError::new(
        ErrorCode::NotApplicable,
        Some(venue),
        "у площадки нет DEX ↔ DEX без бирж (вселенная, заёмщик, обмен выручки)",
    )
}
