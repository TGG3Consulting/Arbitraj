//! Файл: venues/bsc_dex/place_pools.rs (модуль resubscribe::place::place_pools)
//! Что делает: решение 579, этап 1 (проект nocex/design.md §2, Н3) — вход Площадки DEX в канал ядра и её окружение
//! слушателей (Pools П) без рыночной подписки:
//! - канал ядра — те же три вызова, что у Parts::pools (parts.rs:155-164), тем же каналом `out`: исполнение и очередь
//!   кошелька (stats.set_out через очередь «ждут места», решение 333), итог записи состояния кошелька (решение 497),
//!   тревога «блок не растёт» головы Parts.heads (решение 282; у головы вселенной set_out нет — тревог она не шлёт;
//!   двойной опрос узла в П — Ф1, docs/TASKS.md);
//! - Pools П: ctx, reg, tokens, out, checks, heads, mids, signals (новые), loading, feed `Feed::with_lag(lag)`, lag, gas,
//!   kept `Kept::new` (без `kept.watch`, emit_pool.rs:82-86), holds, transfers, only None. Без graph_owner, shallow_build,
//!   on_clear / on_rise (слабые ссылки events_lag.rs:51-55, depth_book.rs:129-133 — без пулов не нужны).
//!
//! Вход в П (`enter`): канал ядра и Pools П, `Heads::run`, `legacy_tip::run`, `atomic_tip::warm`, `native_warm::run` (584), книги по chainId
//! (как resubscribe.rs:150-184; Ryze — без монет рынка), задачи кошельков `wallets(p, Some(Pools П))`.
//! Выход из П (`leave`): abort + await задач П, очистка книг по Started П тем же кодом, что у stop
//! (resubscribe.rs:92-105); кошельки — только при остановке (при передаче их пересобирает subscribe_locked).
//! Pools П нужен задачам кошельков (resubscribe_wallets.rs: канал ядра для WalletQueue, события баланса).
//! Parts::pools (под сторожем) не меняется.
//! Кто вызывает: place_tasks.rs (enter, leave).
//! От чего зависит: parts.rs, pools/{listen, progress, loading, emit_pool}.rs, node/receipts.rs, send/stats.rs,
//! wallet/persist.rs, gateway/core_out_must.rs, send/legacy_tip.rs, exec/atomic_tip.rs, книги (hashflow, native_rfq, tokenlon, gladius, raindex, ryze, hanji, fermi).
//! Настройки: нет.

use tokio::sync::mpsc;

use crate::gateway::events::MarketEvent;
use crate::settings::evm_profiles::{BASE_MAINNET, ETHEREUM_MAINNET};
use crate::venues::bsc_dex::parts::Parts;
use crate::venues::bsc_dex::pools::listen::Pools;

use super::super::{Started, Subs};

/// Что делает: ставит канал ядра (как parts.rs:155-164) и собирает Pools П. Принимает: состояние адаптера, канал
/// событий ядра. Возвращает: окружение слушателей Площадки. Ошибок нет.
pub(super) fn build(p: &Parts, out: mpsc::Sender<MarketEvent>) -> Pools {
    p.stats.set_out(crate::gateway::core_out_must::MustOut::new(
        out.clone(),
        &p.ctx.settings,
        &p.ctx.journal,
    ));
    crate::venues::bsc_dex::wallet::persist::set_stats(&p.ctx.venue().0, p.stats.clone());
    p.heads.stall.set_out(out.clone());
    let kept = crate::venues::bsc_dex::pools::emit_pool::Kept::new(&out, &p.registry, &p.ctx);
    Pools {
        ctx: p.ctx.clone(),
        reg: p.registry.clone(),
        tokens: p.tokens.clone(),
        out,
        checks: p.checks.clone(),
        heads: p.heads.clone(),
        mids: p.mids.clone(),
        signals: Default::default(),
        loading: Default::default(),
        feed: crate::venues::bsc_dex::node::receipts::Feed::with_lag(p.lag.clone()),
        lag: p.lag.clone(),
        gas: p.gas.clone(),
        kept,
        holds: p.registry.holds().clone(),
        transfers: Default::default(),
        only: None,
    }
}

impl Subs {
    /// Что делает: канал ядра Площадки (последний attach). Ошибок нет.
    pub(super) fn place_out(&self) -> Option<mpsc::Sender<MarketEvent>> {
        self.place
            .run
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .out
            .clone()
    }

    /// Что делает: выход из П — abort + await задач, очистка книг по Started П в канале `out`; `wallets` — и задачи
    /// кошельков. Ошибок нет.
    pub(super) async fn leave(
        &self,
        p: &Parts,
        wallets: bool,
        out: Option<mpsc::Sender<MarketEvent>>,
    ) {
        let (mut tasks, started) = {
            let mut r = self.place.run.lock().unwrap_or_else(|x| x.into_inner());
            (std::mem::take(&mut r.tasks), std::mem::take(&mut r.started))
        };
        if wallets {
            self.pools.lock().unwrap_or_else(|x| x.into_inner()).take();
            tasks.append(&mut *self.wallet_tasks.lock().unwrap_or_else(|x| x.into_inner()));
        }
        for t in &tasks {
            t.abort();
        }
        for t in tasks {
            let _ = t.await;
        }
        // Очистка — тем же кодом, что у stop (resubscribe.rs:92-105).
        if let Some(out) = out {
            crate::venues::bsc_dex::hashflow::feed::clear(p, &out).await;
            crate::venues::bsc_dex::native_rfq::book::clear(p, &out).await;
            crate::venues::bsc_dex::tokenlon::book::clear(p, &out).await;
            crate::venues::bsc_dex::gladius::book::clear(p, &out).await;
            crate::venues::bsc_dex::raindex::book::clear(p, &out).await;
            if started.base_books {
                crate::venues::bsc_dex::ryze::book::clear(p, &out).await;
                crate::venues::bsc_dex::hanji::feed::clear(p, &out).await;
            }
            if started.eth_books {
                crate::venues::bsc_dex::fermi::markets::clear(p, &out).await;
            }
        }
    }

    /// Что делает: вход в П — канал ядра, Pools П, задачи; `wallets` — и задачи кошельков. Ошибок нет.
    pub(super) async fn enter(&self, p: &Parts, wallets: bool) {
        let Some(out) = self.place_out() else { return };
        let pools = build(p, out.clone());
        let eth_books = p.ctx.chain_id() == Some(ETHEREUM_MAINNET);
        let base_books = p.ctx.chain_id() == Some(BASE_MAINNET);
        let mut new = vec![tokio::spawn(p.heads.clone().run(p.ctx.clone()))];
        if eth_books {
            new.push(tokio::spawn(crate::venues::bsc_dex::tokenlon::book::run(
                p.clone(),
                out.clone(),
            )));
            new.push(tokio::spawn(crate::venues::bsc_dex::fermi::markets::run(
                p.clone(),
                out.clone(),
            )));
        }
        if base_books {
            new.push(tokio::spawn(crate::venues::bsc_dex::ryze::book::run(
                p.clone(),
                vec![],
                out.clone(),
            )));
            new.push(tokio::spawn(crate::venues::bsc_dex::hanji::feed::run(
                p.clone(),
                out.clone(),
            )));
        }
        new.push(tokio::spawn(crate::venues::bsc_dex::send::legacy_tip::run(
            p.ctx.clone(),
        )));
        new.push(tokio::spawn(
            crate::venues::bsc_dex::exec::atomic_tip::warm(p.ctx.clone()),
        ));
        // Решение 584: прогрев нативного V4 — и в П, иначе его ворота закрыты навсегда (как resubscribe.rs).
        new.push(tokio::spawn(
            crate::venues::bsc_dex::exec::native_warm::run(p.ctx.clone()),
        ));
        new.push(tokio::spawn(crate::venues::bsc_dex::native_rfq::book::run(
            p.clone(),
            out.clone(),
        )));
        new.push(tokio::spawn(crate::venues::bsc_dex::gladius::book::run(
            p.clone(),
            out.clone(),
        )));
        new.push(tokio::spawn(crate::venues::bsc_dex::raindex::book::run(
            p.clone(),
            out.clone(),
        )));
        new.push(tokio::spawn(crate::venues::bsc_dex::hashflow::feed::run(
            p.clone(),
            out.clone(),
        )));
        {
            let mut r = self.place.run.lock().unwrap_or_else(|x| x.into_inner());
            r.tasks = new;
            r.started = Started {
                base_books,
                eth_books,
            };
        }
        if wallets {
            self.wallets(p, Some(pools)).await;
        }
    }
}
