//! Файл: core/deal_cash.rs
//! Что делает: решение 770 — снимок валют сделки на момент входа (Deal.cash): валюта сети, валюты пар, коэффициенты K и
//! план возврата с обменами. Возврат, повтор, ручная кнопка и восстановление берут валюту, адрес, сеть и K только отсюда:
//! смена настроек идущую сделку не меняет. None — у обеих сторон валюта одна, запись сделки прежняя.
//! Кто вызывает: core/deal.rs (поле Deal.cash). Заполняют пакеты П4.2 и П8.1.
//! От чего зависит: core/types (Asset, VenueId).
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, VenueId};

/// Снимок валют сделки.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DealCash {
    /// Валюта сети D — единица учёта.
    pub unit: String,
    /// Валюта пары покупки.
    pub buy: String,
    /// K входа по биржам и валютам.
    pub k: Vec<Rate>,
    /// За что продаём по плану: валюта пары на бирже, D или R на DEX.
    pub sell: String,
    /// Продажа на DEX не за D: монета с адресом.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dex_out: Option<Asset>,
    /// План возврата; None — возврат не нужен.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Back>,
}

/// Коэффициент K валюты на бирже, по которому сделка вошла.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rate {
    pub venue: VenueId,
    pub cur: String,
    pub k: Decimal,
    /// Введён человеком.
    pub manual: bool,
    /// Когда получен.
    pub at: DateTime<Utc>,
}

/// План возврата выручки.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Back {
    /// Валюта возврата R.
    pub cur: String,
    /// R с адресом и сетью.
    pub asset: Asset,
    /// Имя сети у биржи.
    pub net: String,
    /// Обмен до вывода.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<SwapPlan>,
    /// Обмен после прихода.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<SwapPlan>,
}

/// План одного обмена валют.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwapPlan {
    pub at: VenueId,
    pub give: String,
    pub take: String,
    /// Базовая валюта пары обмена.
    pub base: String,
    /// Покупаем базовую (нет — продаём).
    pub buy: bool,
}
