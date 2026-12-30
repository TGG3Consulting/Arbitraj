//! Файл: venues/bsc_dex/parts.rs
//! Что делает: общее состояние адаптера DEX в памяти (блоки, токены, пулы, проверки, цена газа, очередь кошелька,
//! ожидаемые поступления, счётчики каналов, сигнал «перепроверить»; кошельковое — по счетам, parts_wallet.rs) и сборка окружений для котировки, сделки и слушателей пулов.
//! Решение 308: pools() запускает фонового владельца графа маршрутов (pools/graph_owner.rs ensure).
//! Решение 321: события пулов, ждущие места в канале ядра. Решение 324: набор — общий на канал ядра (gateway/core_out.rs,
//! находится по каналу в pools(); pools/emit_pool.rs Kept), а не поле адаптера.
//! Кто вызывает: mod.rs.
//! От чего зависит: ctx.rs, node/heads.rs, tokens.rs, pools/*, check/state.rs, check/deal_taxes.rs, quote/*, exec/txs.rs, send/stats.rs, wallet/nonce.rs,
//! wallet/inflows.rs.
//! Настройки: нет.

use tokio::sync::mpsc;

use crate::gateway::events::MarketEvent;

use super::check::state::Checks;
use super::ctx::Ctx;
use super::exec::txs::Env;
use super::node::heads::Heads;
use super::pools::discover::Scanned;
use super::pools::listen::Pools;
use super::pools::mids::Mids;
use super::pools::registry::Registry;
use super::quote::Quoting;
use super::quote::gas::GasPrice;
use super::send::stats::Stats;
use super::tokens::Tokens;
use super::wallet::inflows::Inflows;
use super::wallet::nonce::Nonces;

/// Состояние адаптера. Дешёво клонируется.
#[derive(Clone)]
pub struct Parts {
    pub ctx: Ctx,
    pub(super) hanji: super::hanji::feed::Cache,
    pub(super) pancakex: super::pancakex::market::Book,
    pub(super) ryze: super::ryze::book::Cache,
    pub(super) slot_markets: super::fermi::markets::Cache,
    pub(super) rfqs: super::hashflow::routing::Book,
    pub(super) dexalot: super::dexalot::Book,
    pub(super) ext: super::ext_source::Books,
    pub(super) airswap: super::airswap::Book,
    pub(super) zeroex: super::zeroex::Book,
    pub(super) textile: super::textile::Book,
    pub(super) epsilon: super::epsilon::Cache,
    pub(super) raindex: super::raindex::book::Cache,
    pub(super) gladius: super::gladius::book::Cache,
    pub(super) tokenlon: super::tokenlon::book::Cache,
    pub(super) native_quotes: super::native_rfq::book::Cache,
    pub heads: Heads,
    pub tokens: Tokens,
    pub(super) scaled_units: super::scaled_token::Units,
    pub nonces: Nonces,
    pub inflows: Inflows,
    pub registry: Registry,
    /// Промежуточные монеты (решение 52).
    pub mids: Mids,
    pub scanned: Scanned,
    pub checks: Checks,
    pub gas: GasPrice,
    pub stats: Stats,
    /// Разрешения кошелька для котировки (wallet/allow_cache.rs).
    pub allow: super::wallet::allow_cache::Allowances,
    /// Очереди «Перепроверить» и «новые пулы» для циклов проверок (check/recheck.rs).
    pub wake: super::check::recheck::Recheck,
    /// «Данные пулов отстают на N блоков» — лента квитанций догоняет без сброса (решение 72).
    pub lag: super::node::events_lag::EventsLag,
    /// Своё состояние каждого кошелька (решение 132, parts_wallet.rs). Поля nonces, inflows, allow выше — кошелька
    /// окружения: у привязанного к счёту (Parts::bound) — этого счёта; у непривязанного — только чтение и пробы.
    pub wallets: super::parts_wallet::Wallets,
    /// Решения 563, 572: вселенная пулов DEX ↔ DEX (parts_universe.rs) — пусто до первого запуска службы; рыночные поля
    /// выше она только читает.
    pub universe: super::parts_universe::Slot,
    /// Этап 2б (Г-11): голова и лента рыночной подписки для вселенной (universe_link.rs); None — подписки нет.
    pub market_link: super::universe_link::LinkCell,
    /// Решение 693: круги DEX ↔ DEX считаются только на своих пулах — ни реестра, ни проверок, ни токенов, ни головы, ни
    /// очереди узла рынка бирж (parts_universe.rs). Так собран бот (BscDex::new); false — только в тестах засева (572).
    pub alone: bool,
    pub place: super::resubscribe::place::Mirror, // Решение 579: зеркало режима Площадки (cycle_parts.rs).
}

impl Parts {
    /// Пустое состояние. Ошибок нет.
    pub fn new(ctx: Ctx) -> Self {
        let registry = Registry::for_venue(ctx.place.id);
        let wake = super::check::recheck::Recheck::over(registry.clone()); // решение 750
        Self {
            ctx,
            rfqs: Default::default(),
            native_quotes: Default::default(),
            tokenlon: Default::default(),
            gladius: Default::default(),
            dexalot: Default::default(),
            ext: Default::default(),
            airswap: Default::default(),
            zeroex: Default::default(),
            textile: Default::default(),
            epsilon: Default::default(),
            raindex: Default::default(),
            ryze: Default::default(),
            pancakex: Default::default(),
            slot_markets: Default::default(),
            hanji: Default::default(),
            heads: Heads::with_registry(registry.clone()),
            tokens: Tokens::default(),
            scaled_units: Default::default(),
            nonces: Nonces::default(),
            inflows: Inflows::default(),
            registry,
            mids: Mids::default(),
            scanned: Scanned::default(),
            checks: Checks::default(),
            gas: GasPrice::default(),
            stats: Stats::default(),
            allow: Default::default(),
            wake,
            lag: Default::default(),
            wallets: Default::default(),
            universe: Default::default(),
            market_link: Default::default(),
            place: Default::default(),
            alone: false,
        }
    }

    /// Окружение котировки. t78 (дополнение 10.11 к 247/252): идёт продажа выхода сделки (gateway/exit_scope.rs) —
    /// итоги проверок с налогами, перепроверенными кошельком этой сделки, поверх общих (check/deal_taxes.rs for_exit).
    /// Ошибок нет.
    pub fn quoting(&self) -> Quoting {
        Quoting {
            ctx: self.ctx.clone(),
            reg: self.registry.clone(),
            checks: self.checks.for_exit(self.ctx.account.as_deref()),
            tokens: self.tokens.clone(),
            heads: self.heads.clone(),
            gas: self.gas.clone(),
            mids: self.mids.clone(),
            allow: self.allow.clone(),
            lag: self.lag.clone(),
            frozen_head: None,
            plan_gas: None,
            exec_quote: false,
            route_fresh: None,
            pinned: None,
        }
    }

    /// Окружение отправки транзакций. Ошибок нет.
    pub fn env(&self) -> Env {
        Env {
            ctx: self.ctx.clone(),
            heads: self.heads.clone(),
            stats: self.stats.clone(),
            gas: self.gas.clone(),
            inflows: self.inflows.clone(),
            allow: self.allow.clone(),
            wake: self.wake.clone(),
        }
    }

    /// Окружение слушателей пулов и проверок; канал событий ядра — и для счётчиков каналов. Ошибок нет.
    pub fn pools(&self, out: mpsc::Sender<MarketEvent>) -> Pools {
        // Решение 333: события ядру из исполнения и очереди кошелька — через очередь «ждут места» шлюза.
        self.stats
            .set_out(crate::gateway::core_out_must::MustOut::new(
                out.clone(),
                &self.ctx.settings,
                &self.ctx.journal,
            ));
        // Решение 497 (W1): итог асинхронной записи состояния кошелька — ядру тем же каналом (wallet/persist.rs).
        super::wallet::persist::set_stats(&self.ctx.venue().0, self.stats.clone());
        // Решение 282: уведомление «блок узла не растёт» шлёт ядру опрос блоков (node/head_stall.rs).
        self.heads.stall.set_out(out.clone());
        let signals = super::pools::progress::Signals::default();
        // Отметка «данные пулов отстают» снята — циклы проверок перепроверяют (решение 72).
        self.lag.on_clear(signals.ready.clone());
        // Направление пула стало глубоким — «пул готов» (решение 73, pools/depth_book.rs).
        self.registry.depth().on_rise(signals.ready.clone());
        // Решение 308: фоновый владелец графа маршрутов — запуск при первой подписке, при пересборке подписки (ленты пулов
        // переподключены) — полная пересборка графа (pools/graph_owner.rs). Работает только при dex.graph_background = да.
        super::pools::graph_owner::ensure(&self.ctx, &self.registry, &self.tokens, out.clone());
        // Решение 403: построитель снимка отбора мелких пулов пар (вне пути котировки, quote/shallow_build.rs).
        super::quote::shallow_build::ensure(&self.ctx, &self.registry, &self.tokens);
        // Решения 321/324: общий набор канала ядра (один на канал — все подписки и пачки и биржи) и запись журнала,
        // когда он опустел.
        let kept = super::pools::emit_pool::Kept::new(&out, &self.registry, &self.ctx);
        kept.watch(&self.ctx, &signals.lost);
        Pools {
            ctx: self.ctx.clone(),
            reg: self.registry.clone(),
            tokens: self.tokens.clone(),
            out,
            checks: self.checks.clone(),
            heads: self.heads.clone(),
            mids: self.mids.clone(),
            signals,
            loading: super::pools::loading::Loading::default(),
            feed: super::node::receipts::Feed::with_lag(self.lag.clone()),
            lag: self.lag.clone(),
            gas: self.gas.clone(),
            kept,
            holds: self.registry.holds().clone(),
            transfers: Default::default(),
            only: None,
        }
    }
}
