//! Файл: venues/bsc_dex/closed/purpose.rs
//! Что делает: решения 627, 667, 670 — цель закрытой отправки: покупка, продажа, круг. По ней — отметка защиты у строителя, слова в
//! сообщениях и чьи пределы действуют. Вынесено из path.rs.
//! Кто вызывает: closed/*. От чего зависит: core/types (Side). Настройки: нет (имена отметок защиты — здесь).

use crate::core::types::Side;

/// Цель закрытой отправки. Других целей у закрытого пути нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Покупка монеты на DEX (CEX ↔ DEX).
    Buy,
    /// Круг DEX ↔ DEX одной транзакцией (closed/cycle.rs).
    Cycle,
    /// Продажа монеты на DEX (решение 670); разрешение перед любым обменом уходит теми же строителями (решение 730).
    Sell,
}

impl Purpose {
    /// Настройка строителя «выключен для этой цели»: её ставит защита от отката (closed/guard.rs), решение 667.
    pub fn off(self) -> &'static str {
        match self {
            Self::Buy => "channel.off_for_buys",
            Self::Cycle => "channel.off_for_cycles",
            Self::Sell => "channel.off_for_sells",
        }
    }

    /// Цель обмена стороны `side` (не круга). Ошибок нет.
    pub fn of(side: Side) -> Self {
        if side == Side::Buy { Self::Buy } else { Self::Sell }
    }

    /// Цель словами: «для покупок», «для кругов». Ошибок нет.
    pub fn words(self) -> &'static str {
        match self {
            Self::Buy => "для покупок",
            Self::Cycle => "для кругов DEX ↔ DEX",
            Self::Sell => "для продаж",
        }
    }
}
