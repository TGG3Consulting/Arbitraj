//! Файл: venues/bsc_dex/pools/universe_pools.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.4 проекта: таблица «Поля Pools вселенной» и «Задачи службы
//! вселенной», Б4, Г-11) — окружение слушателей вселенной и задачи проверок ТЕМИ ЖЕ функциями, что у подписки на рынок
//! (pools/market.rs), на Pools вселенной:
//! - build — Pools: ctx — окружение служб (своя очередь); reg, tokens, checks, mids, holds — вселенной; out — свой
//!   канал (читает universe_kick.rs, в ядро не идёт); голова — общая с рынком (MarketLink) или своя (Universe.heads);
//!   лента — последователь рыночной (node/receipts_follow.rs: одна задача ленты, но свои подписки, «соединения» и
//!   «сброс» — review-2b Б1, Б2) или своя Feed::with_lag; lag — всегда свой (Universe.lag); gas — общий кэш; signals,
//!   loading, kept,
//!   transfers — свои; only — Universe.selected (Н7). Фоновый граф и отбор мелких — свои (по реестру вселенной);
//! - spawn — задачи: своя голова и прогрев цены газа (только без рынка — с рынком их ведёт рыночная подписка), крючки,
//!   налоги служебной монеты, пробы через исполнитель, сверка с квотером, комиссия V3-форков, Integral, лесенки; налоги
//!   монет — universe_select.rs (список токенов растёт с отбором). index_watch, aqua_history и history_v4 — не нужны
//!   (заменены импортом и хвостом, С1); наблюдатель новых пулов — universe_watch.rs.
//!
//! Кто вызывает: pools/universe_live.rs.
//! От чего зависит: parts.rs, parts_universe.rs, uni_runtime.rs, universe_link.rs, pools/{listen, progress, emit_pool, graph_owner,
//! fee_watch, per_block_integral, ladder_wake}.rs, check/{cycle, pass_cycle, quoter_cycle, service_tax}.rs,
//! quote/{warm, shallow_build}.rs, node/receipts.rs.
//! Настройки: через вызываемые (как у рынка).

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::gateway::events::MarketEvent;
use crate::gateway::urgency::{Urgency as Class, scope};

use super::super::check::{cycle, pass_cycle, quoter_cycle, service_tax};
use super::super::node::receipts::Feed;
use super::super::parts::Parts;
use super::super::parts_universe::Universe;
use super::super::uni_runtime;
use super::super::universe_link::MarketLink;
use super::listen::Pools;

/// Pools вселенной (см. шапку). Принимает: состояние адаптера, вселенную, свой канал событий, связь с рынком (None —
/// свои голова и лента). Ошибок нет.
pub fn build(p: &Parts, u: &Universe, out: mpsc::Sender<MarketEvent>, link: Option<&MarketLink>) -> Pools {
    let ctx = p.service_ctx();
    let signals = super::progress::Signals::default();
    let (heads, feed, lag) = match link {
        // Суд по review-2b: лента рынка общая (одна задача ленты), но подписки и «соединения» вселенной — в её
        // последователе со своим признаком отставания (node/receipts_follow.rs): рыночная раздача и снятие «сброса»
        // рынка пачек вселенной не видят (Б1, Б2).
        Some(l) => {
            u.lag.on_clear(signals.ready.clone());
            (uni_runtime::heads(&l.heads), l.feed.follower(u.lag.clone(), ctx.clone()), u.lag.clone())
        }
        None => {
            u.lag.on_clear(signals.ready.clone());
            (uni_runtime::heads(&u.heads), Feed::with_lag(u.lag.clone()), u.lag.clone())
        }
    };
    u.reg.depth().on_rise(signals.ready.clone());
    super::graph_owner::ensure(&ctx, &u.reg, &u.tokens, out.clone());
    super::super::quote::shallow_build::ensure(&ctx, &u.reg, &u.tokens);
    let kept = super::emit_pool::Kept::new(&out, &u.reg, &ctx);
    kept.watch(&ctx, &signals.lost);
    let tokens = u.tokens.pin_anchor(&ctx); // 579 эт. 3 (A9): якорь вселенной — закреплённый, при сборке сеанса.
    Pools {
        ctx,
        reg: u.reg.clone(),
        tokens,
        out,
        checks: u.checks.clone(),
        heads,
        mids: u.mids.clone(),
        signals,
        loading: Default::default(),
        feed,
        lag,
        gas: if p.alone { u.gas.apart() } else { p.gas.clone() },
        kept,
        holds: u.reg.holds().clone(),
        transfers: Default::default(),
        only: Some(u.selected.clone()),
    }
}

/// Задачи проверок и состояния (см. шапку). Принимает: Pools вселенной, вселенную, свои ли голова и лента. Возвращает:
/// задачи (останавливает universe_live.rs). Ошибок нет.
pub fn spawn(pools: &Pools, u: &Universe, own: bool) -> Vec<JoinHandle<()>> {
    let p = pools.clone();
    let mut t = Vec::new();
    if own {
        // Решение 640-а: по этой голове и цене газа считаются круги — опрос и прогрев всегда в основной среде.
        // Замки чтений у них исходные: круг ждёт прогрев, а не шлёт второй такой же запрос.
        t.push(uni_runtime::on_main(&p.ctx, |c| u.heads.clone().run(c)));
        t.push(uni_runtime::on_main(&p.ctx, |c| super::super::quote::warm::run(c, u.heads.clone(), u.gas.clone())));
    }
    t.push(tokio::spawn(scope(Class::Check, service_tax::run(p.clone()))));
    t.push(tokio::spawn(scope(Class::Check, cycle::hooks(p.clone(), u.wake.hooks.clone()))));
    t.push(tokio::spawn(scope(Class::Background, pass_cycle::run(p.clone(), u.wake.pass.clone()))));
    t.push(tokio::spawn(quoter_cycle::run(p.clone(), u.wake.quoter.clone())));
    t.push(tokio::spawn(super::fee_watch::run(p.clone())));
    t.push(tokio::spawn(scope(Class::Background, super::per_block_integral::run(p.clone()))));
    t.push(tokio::spawn(super::universe_load::run(p.clone())));
    t.push(tokio::spawn(super::ladder_wake::run(p)));
    t
}
