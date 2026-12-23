//! Файл: gateway/symbol_read.rs
//! Что делает: итог symbol() одного токена (решение 561) — дословно вынесено из gateway/contract.rs (ориентир 200
//! строк, решение 586 добавило объявление разрешений); путь contract::SymbolRead прежний — реэкспорт.
//! Кто вызывает: gateway/contract.rs (dex_token_symbols), venues/bsc_dex/token_symbols.rs. Настройки: нет.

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
