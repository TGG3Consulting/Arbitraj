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

pub mod allow;
pub mod best_of;
pub mod check;
pub mod closed;
pub mod coins;
pub mod connection;
pub mod hashflow;
pub mod pancakex;
pub mod ryze;
mod native_rfq;
mod gladius;
mod raindex;
mod epsilon;
pub mod hanji;
mod source_quote;
mod textile;
mod zeroex;
pub(crate) mod tokenlon;
mod airswap;
mod dexalot;
mod rfq_api;
mod ext_source;
pub(crate) mod tristero;
mod keyed_price;
mod fermi;
pub(crate) use fermi::bopamm_profile::configured as bopamm_configured;
mod clipper;
mod fynd;
mod rfq_skip;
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
pub mod ctx_service;
pub mod ctx_url;
pub mod ctx_wallet;
pub mod dex_venues;
pub mod directory;
pub mod errors;
pub mod exec;
pub mod fast_hash;
pub mod frozen;
mod frozen_paths;
pub mod frozen_upper;
pub mod gas_ticker;
pub mod math;
pub mod node;
pub mod num;
pub mod parts;
pub mod parts_universe;
pub mod uni_runtime;
pub mod universe_link;
pub mod cycle_parts;
pub mod universe_ready;
pub mod place_label;
pub mod place_cash;
pub mod parts_wallet;
pub mod profile_chain;
pub mod pools;
pub mod quote;
pub mod resolve;
pub mod resolve_bundle;
pub mod resolve_cycle;
pub mod resolve_single;
pub mod resolve_withdraw;
pub mod module_pin;
pub mod resubscribe;
pub mod resubscribe_rule;
pub mod resubscribe_wallets;
mod rfq_active;
mod scaled_token;
mod token_symbols;
pub mod send;
pub mod settings_epoch;
pub mod secrets_wait;
pub mod settings_wait;
pub mod signal_epoch;
pub mod tokens;
pub mod tokens_convert;
mod tokens_decimals; mod tokens_list; mod tokens_sync; // решение 669: указатель по адресу, дозасев вселенной
pub mod tokens_universe;
pub mod trade_path;
pub mod venue;
mod venue_universe;
mod venue_scan;
pub mod venue_account;
mod venue_convert;
pub mod venue_sell_for;
mod venue_flash;
mod venue_executor;
mod venue_allow;
mod venue_module;
mod venue_lenders;
mod venue_cycle_balance;
mod venue_graph;
mod venue_screen; // Решение 579, этап 4 (cc 12): данные экранов в П.
#[cfg(test)]
mod venue_stack_tests;
#[cfg(test)]
mod replay_node;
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
        // Решение 582: очередь узла площадки — сторожу расчётов ядра (gateway/wait_board.rs).
        node::board_reg::register(&ctx);
        // Решение 693: круги DEX ↔ DEX от биржевой части не зависят.
        Self::of(Parts { alone: true, ..Parts::new(ctx) })
    }

    /// Адаптер на готовых частях (реестр пулов, проверки). Решение 594: тесты ядра — на пулах записи.
    pub fn of(p: Parts) -> Self {
        // Контекст KyberSwap-исполнения из общих зависимостей; кошелёк — у вида на счёт (решение 132).
        let kctx = crate::venues::kyberswap::ctx::Ctx {
            settings: p.ctx.settings.clone(),
            vault: p.ctx.vault.clone(),
            http: p.ctx.http.clone(),
            journal: p.ctx.journal.clone(),
            raw: p.ctx.raw.clone(),
            pace: Default::default(),
            wallet: None,
        };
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
    /// Решение 584 (Д5): с ней же — фоновые сверки нативного пути (exec/native_warm.rs), до подписки и цикла налогов.
    pub fn watch_settings(
        &self,
        rx: tokio::sync::broadcast::Receiver<crate::settings::live::Change>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(exec::native_warm::run(self.p.clone()));
        tokio::spawn(exec::bv3_watch::run(self.p.clone())); // решение 617: снята пауза Balancer V3 — событие
        self.subs.watch(self.p.clone(), rx)
    }
}
