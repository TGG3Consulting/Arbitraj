//! Файл: core/types/send_stall.rs
//! Что делает: решение 497 (E1, spec-Q §3.2) — контракт застревания и разрешения очереди кошелька в событии WalletQueue:
//! Stall (транзакция nonce не входит: вид и цена последней поданной попытки, нехватка газа, ждущий вопрос) и Resolved
//! (чем кончилось: исходная, замещение, отмена, чужая, вручную). Единственный источник имён для Telegram
//! (notify/queue_alert.rs) — тексты берут поля как есть. В SQLite не пишется (как WalletQueue.overdue).
//! Кто вызывает: адаптер DEX (venues/bsc_dex/wallet/queue_stall.rs — порождает), ядро (core/queue_notify.rs —
//! пересылает), notify/queue_alert*.rs (читает).
//! От чего зависит: alloy-primitives, chrono, rust_decimal, serde.
//! Настройки: нет.

use alloy_primitives::{B256, U256};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Вид поданной попытки nonce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttemptKind {
    /// Исходная транзакция.
    Original,
    /// Замещение того же свопа (решение 497 R1).
    Replace,
    /// Пустая отмена.
    Cancel,
}

/// Монеты газа не хватает на следующую попытку (spec-Q §2.6 Q3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GasShort {
    /// Баланс кошелька, wei.
    pub have_wei: U256,
    /// Нужно на попытку (цена × лимит газа), wei.
    pub need_wei: U256,
    pub nonce: u64,
    /// Какую попытку подать нечем.
    pub for_attempt: AttemptKind,
}

/// Ждём ответ человека на вопрос о цене газа (spec-Q §2.17 п. 6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GasAsk {
    pub deal: String,
    pub nonce: u64,
    pub need_wei: U256,
    pub need_usdt: Decimal,
}

/// Транзакция nonce не входит в блок — данные для алерта застревания.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stall {
    /// Первая отправка исходной транзакции nonce.
    pub since: DateTime<Utc>,
    pub nonce: u64,
    /// Вид операции и монета (из Watch, до отправки): «продажа EDEN», «approve HUMA».
    pub op: String,
    /// Номер последней поданной попытки; 0 — подана только исходная.
    pub attempt_no: u32,
    /// Вид последней поданной.
    pub attempt: AttemptKind,
    /// Её цена газа, gwei.
    pub gwei: Decimal,
    /// Голова узла в момент события.
    pub block: u64,
    #[serde(default)]
    pub gas_short: Option<GasShort>,
    #[serde(default)]
    pub ask: Option<GasAsk>,
}

/// Чем разрешилось застревание.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResolvedBy {
    Original,
    Replace,
    Cancel,
    /// nonce занят транзакцией, разобрать которую не удалось.
    Foreign,
    /// Очередь снята человеком.
    Manual,
}

/// Застревание разрешилось (событие Free после события со stall).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resolved {
    pub by: ResolvedBy,
    /// Кто снял (Manual: источник команды); None — неизвестно или не Manual.
    #[serde(default)]
    pub by_who: Option<String>,
    /// Вошедшая транзакция.
    #[serde(default)]
    pub hash: Option<B256>,
    /// Номер вошедшей попытки (0 — исходная).
    #[serde(default)]
    pub landed_no: Option<u32>,
    /// Цена вошедшей, gwei.
    #[serde(default)]
    pub landed_gwei: Option<Decimal>,
    pub op: String,
    pub nonce: u64,
    #[serde(default)]
    pub block: Option<u64>,
    /// Сколько попыток было подано.
    pub attempt_no: u32,
    /// Секунд от первой отправки исходной.
    pub after_s: u64,
}

/// Цена газа wei → gwei (9 знаков, без потерь). Ошибок нет: не помещается в Decimal — None.
pub fn wei_to_gwei(wei: U256) -> Option<Decimal> {
    let w: u128 = wei.try_into().ok()?;
    let d = Decimal::from_i128_with_scale(i128::try_from(w).ok()?, 9);
    Some(d.normalize())
}
