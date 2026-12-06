//! Файл: venues/bsc_dex/mod.rs
//! Что делает: адаптер DEX в сети BSC (PancakeSwap, Uniswap; один кошелёк, один узел) — реализация контракта
//! gateway/contract.rs. Всё общение с узлом и контрактами — внутри этой папки; наружу — типы ядра и единые ошибки.
//! Кто вызывает: main.rs (создаёт и регистрирует в реестре шлюза).
//! От чего зависит: файлы этой папки, gateway, settings, secrets, storage.
//! Настройки: docs/SETTINGS.md — «Узел BSC», «DEX», «Отправка транзакций», venue.* и feed.* с областью bsc_dex.
//!
//! Только по официальной документации и данным самого блокчейна (CLAUDE.md, решение 23). Источники —
//! README.md этой папки и шапки файлов. Разработка по шагам Issue #7: 1a (узел, кошелёк, проверка подключения),
//! 1b (пулы), 1c (математика, котировка, проверки), 1d (исполнение, каналы отправки), 1e (умный режим).
//! Здесь — сам адаптер (BscDex); общее состояние — parts.rs; функции контракта — venue.rs.

mod airswap;
pub mod best_of;
pub mod check;
pub mod coins;
pub mod connection;
mod dexalot;
mod epsilon;
mod fermi;
mod gladius;
pub mod hanji;
pub mod hashflow;
mod keyed_price;
mod native_rfq;
pub mod pancakex;
mod raindex;
pub mod ryze;
mod source_quote;
mod textile;
pub(crate) mod tokenlon;
mod zeroex;
pub(crate) use fermi::bopamm_profile::configured as bopamm_configured;
mod clipper;
pub mod connection_approve;
pub mod connection_events;
pub mod connection_extra;
pub mod connection_gas;
pub mod connection_inherit;
pub mod connection_sync;
pub mod ctx;
pub mod ctx_block;
pub mod ctx_chain;
pub mod ctx_place;
pub mod ctx_url;
pub mod ctx_wallet;
pub mod dex_venues;
pub mod directory;
pub mod errors;
pub mod exec;
pub mod fast_hash;
pub mod frozen;
mod fynd;
pub mod gas_ticker;
pub mod math;
pub mod node;
pub mod num;
pub mod parts;
pub mod parts_wallet;
pub mod place_label;
pub mod pools;
pub mod profile_chain;
pub mod quote;
pub mod resolve;
pub mod resolve_bundle;
pub mod resolve_cycle;
pub mod resolve_single;
pub mod resolve_withdraw;
pub mod resubscribe;
pub mod resubscribe_wallets;
mod rfq_active;
mod rfq_skip;
mod scaled_token;
pub mod secrets_wait;
pub mod send;
pub mod settings_epoch;
pub mod settings_wait;
pub mod signal_epoch;
pub mod tokens;
pub mod trade_path;
pub mod venue;
pub mod venue_account;
#[cfg(test)]
mod venue_stack_tests;
pub mod wallet;

use parts::Parts;

/// Адаптер DEX.
pub struct BscDex {
    p: Parts,
    /// Подписка на рынок: задачи, последний список, пересборка при изменении настроек промежуточных монет.
    subs: resubscribe::Subs,
    /// Исполнение свопа через агрегатор KyberSwap (решение 91, настройка exec.via_kyber): свой контекст из тех же
    /// зависимостей. Сигналы, цены и подбор размера остаются на bsc_dex; KyberSwap — только маршрут и своп на сделке.
    kyber: crate::venues::kyberswap::state::Parts,
}

impl BscDex {
    /// Создаёт адаптер. Ничего не подключает: соединения открываются по запросу ядра.
    pub fn new(ctx: ctx::Ctx) -> Self {
        // Контекст KyberSwap-исполнения из общих зависимостей (настройки, секреты, HTTP, журнал, сырые логи).
        let kctx = crate::venues::kyberswap::ctx::Ctx {
            settings: ctx.settings.clone(),
            vault: ctx.vault.clone(),
            http: ctx.http.clone(),
            journal: ctx.journal.clone(),
            raw: ctx.raw.clone(),
            pace: Default::default(),
            // Решение 132: кошелёк — у вида адаптера на счёт (venue_account.rs); здесь — без кошелька.
            wallet: None,
        };
        let p = Parts::new(ctx);
        // Решение 112: свопы KyberSwap идут тем же кошельком — одна очередь и один запомненный nonce с переводами
        // и свопами bsc_dex (раньше у KyberSwap был свой замок и nonce только от узла).
        let (lock, next) = p.nonces.shared();
        let kyber = crate::venues::kyberswap::state::Parts::with_wallet(kctx, lock, next);
        Self {
            p,
            subs: resubscribe::Subs::default(),
            kyber,
        }
    }

    /// Пересобирать подписку при изменении dex.intermediate_* (решение 52) — resubscribe.rs. Принимает: приёмник
    /// изменений настроек. Возвращает: задачу наблюдателя. Ошибок нет.
    pub fn watch_settings(
        &self,
        rx: tokio::sync::broadcast::Receiver<crate::settings::live::Change>,
    ) -> tokio::task::JoinHandle<()> {
        self.subs.watch(self.p.clone(), rx)
    }
}
