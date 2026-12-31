//! Файл: core/touched.rs
//! Что делает: тип Touched — что изменилось в рыночном состоянии после события адаптера.
//! Кто вызывает: core/market_state.rs (создаёт), core/tick.rs (по нему решает, что пересчитать).
//! От чего зависит: core/types.
//! Настроек нет.

use alloy_primitives::Address;

use crate::core::types::{
    Cash, CoinCheck, ExitGap, PoolCheck, PoolRef, SendChannelStats, VenueId, WalletQueue,
    WalletQueueState,
};

/// Что изменилось после события — по этому ядро решает, что пересчитать.
#[derive(Debug, Clone)]
pub enum Touched {
    /// Новый стакан монеты. `first` — стакан этой монеты на площадке пришёл впервые (или после сброса).
    Book {
        venue: VenueId,
        ticker: String,
        first: bool,
        received_at: chrono::DateTime<chrono::Utc>,
        exchange_time: Option<chrono::DateTime<chrono::Utc>>,
        /// Валюта пары (решение 770).
        cash: Cash,
    },
    /// Новое состояние пула. `first` — пул встречен впервые. `pool` — какой пул (решение 245: пулы маршрута сделки).
    /// `block` — номер блока состояния (Pool.block; решение 322 — в запись core.signal_hold).
    RfqMarkets {
        source: crate::gateway::events::SourceId,
        venue: VenueId,
        tokens: Vec<Address>,
        changed: bool,
        expires_ms: Option<i64>,
    },
    Pool {
        venue: VenueId,
        tokens: (Address, Address),
        pool: PoolRef,
        first: bool,
        block: u64,
    },
    /// Площадка объявила данные монеты недостоверными — стакан удалён.
    Invalidated {
        venue: VenueId,
        ticker: String,
        /// Адрес монеты от DEX (решение 211, ревью В2); биржа — None.
        address: Option<Address>,
    },
    CoinCheck(CoinCheck),
    PoolCheck(PoolCheck),
    Channel(SendChannelStats),
    /// Очередь кошелька DEX изменилась: новое и прошлое состояние (уведомления — core/tick.rs).
    WalletQueue {
        queue: WalletQueue,
        prev: Option<WalletQueueState>,
    },
    /// Биржа сообщила монеты с торгуемой спот-парой — пересборка справочника и подписок.
    SpotPairs,
    /// DEX сообщил монеты с ещё не прочитанными пулами; `changed` — список изменился (пересборка справочника).
    PoolsLoading {
        changed: bool,
    },
    /// Адаптер DEX закончил первый проход проверки налогов: [прошли, не прошли, ждут пула, не задана настройка, пулы
    /// застряли].
    CheckPass {
        venue: VenueId,
        counts: [usize; 5],
    },
    /// Изменение баланса по событию — сверка с ожидаемыми зачислениями (credit_watch.rs, решение 76).
    Balance(crate::core::types::BalanceChange),
    /// Сообщение адаптера для уведомлений.
    Notice {
        venue: VenueId,
        code: String,
        text: String,
    },
    /// Решение 248: замер реального выхода продажи ниже модели — закрыть монету для входа (core/exit_gap.rs).
    ExitGap(ExitGap),
    /// Решение 497 (W1): итог записи состояния кошелька DEX (core/wallet_persist.rs).
    WalletPersist(crate::core::types::WalletPersist),
}
