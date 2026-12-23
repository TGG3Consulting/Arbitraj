//! Файл: gateway/contract_types.rs
//! Что делает: типы ответов контракта адаптера — ConnectionCheck (кнопка «Проверить подключение») и SymbolRead (решение
//! 561, итог symbol() токена). Перенесены из gateway/contract.rs дословно (решение 579, этап 3, Н9: contract.rs нетто
//! ≤ 0 строк); contract.rs их реэкспортирует — пути `gateway::contract::{ConnectionCheck, SymbolRead}` прежние.
//! Кто вызывает: gateway/contract.rs (Venue), адаптеры, ядро, интерфейс.
//! От чего зависит: serde.
//! Настройки: нет.

use serde::{Deserialize, Serialize};

/// Результат кнопки «Проверить подключение».
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionCheck {
    /// true — «Подключено».
    pub ok: bool,
    /// Точная причина сбоя или краткое описание успеха (например, права ключа).
    pub details: String,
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
