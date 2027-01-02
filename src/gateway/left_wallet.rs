//! Файл: gateway/left_wallet.rs
//! Что делает: решение 770, П7.3, часть 3 — вопрос «уходил ли токен с кошелька DEX и может ли ещё уйти» (Venue::left_wallet). Им по нажатию человека доказывают, что обмена валюты возврата не было:
//! хеш обмена мог потеряться вместе с процессом, а событие Transfer с кошелька — нет. Ответ — только чтение узла; кому принадлежит уход, решает ядро (core/cash_swap/proof.rs).
//! Кто вызывает: gateway/contract.rs, core/cash_swap/proof.rs, venues/bsc_dex/wallet/left.rs. От чего зависит: ничего. Настроек нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

/// Что известно об обмене.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LeftAsk {
    /// Когда записан его ID: раньше он уйти не мог.
    pub since: DateTime<Utc>,
    /// Блок прошлого обмена этих же денег: он уже в учёте, смотрят после него.
    pub after: Option<u64>,
    /// Хеш и nonce, если бот успел их узнать.
    pub tx: Option<(String, u64)>,
}

/// Уход токена с кошелька одной транзакцией.
#[derive(Debug, Clone, PartialEq)]
pub struct Left {
    pub tx: String,
    pub sum: Decimal,
    /// Время блока; None — узел его не отдал.
    pub at: Option<DateTime<Utc>>,
    pub block: u64,
    /// Её nonce — тот, с которым отправляли обмен, а хеш другой: похоже на его замещение.
    pub same_nonce: bool,
}

/// Ответ узла.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LeftWallet {
    /// Все уходы ненулевых сумм, по порядку блоков.
    pub gone: Vec<Left>,
    /// Почему обмен ещё может войти. None — ждать нечего.
    pub open: Option<String>,
}
