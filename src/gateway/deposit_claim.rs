//! Файл: gateway/deposit_claim.rs
//! Что делает: данные поиска депозита у получателя — заявка отправителя (DepositClaim) и поиск независимого сетевого
//! депозита по принятому выводу (DepositSearch). Вынесено из contract.rs решением 594 без правок (размер файла);
//! прежний путь gateway::contract::{DepositClaim, DepositSearch} сохранён реэкспортом.
//! Кто вызывает: gateway/contract.rs (deposit_status_for, recent_deposits), ядро (transfers.rs, cex_receipt.rs),
//! адаптеры (bsc_dex/wallet, poloniex/deposits.rs).
//! От чего зависит: core/types (VenueId), chrono, rust_decimal.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::VenueId;

/// Идентификатор заявки отправителя и её подтверждённый приход в единицах получателя.
#[derive(Debug, Clone)]
pub struct DepositClaim {
    pub sender: VenueId,
    pub withdrawal_id: String,
    pub deal: String,
    /// Только из подтверждённого ответа и известных единиц, для выбора из нескольких логов.
    pub expected: Option<Decimal>,
}

/// Данные уже принятого вывода для поиска независимого сетевого депозита.
/// Поля поступления берутся только из приватной записи получателя.
#[derive(Clone)]
pub struct DepositSearch {
    pub tx: String,
    pub network: String,
    pub address: String,
    pub expected: Decimal,
    pub started: chrono::DateTime<chrono::Utc>,
}
