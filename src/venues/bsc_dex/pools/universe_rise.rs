//! Файл: venues/bsc_dex/pools/universe_rise.rs
//! Что делает: один подъём службы вселенной DEX ↔ DEX — от готовых настроек до остановки: привратник очереди служб, сеанс слушателей,
//! проходы волн, обход старых пулов. Отдельно от pools/universe.rs, потому что подъём идёт в среде, выбранной на этом подъёме
//! (решение 640-а: своя, если задана dex_dex.runtime_threads, иначе основная), а ожидание настроек — всегда в основной.
//! Подъём упал — его привратник и сеанс погашены: следующий подъём не встретит второго комплекта задач.
//! Кто вызывает: pools/universe.rs (run).
//! От чего зависит: parts.rs, parts_universe.rs, tokens_universe.rs, node/service_pace.rs, pools/{universe, universe_live, universe_old,
//! universe_unrated, universe_session}.rs.
//! Настройки: через вызываемые.

use std::sync::Arc;

use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;

use crate::gateway::errors::GatewayResult;

use super::super::node::service_pace;
use super::super::parts::Parts;
use super::super::parts_universe::Universe;
use super::super::tokens_universe::anchor;
use super::universe::{disabled, passes};
use super::universe_live::{self, Found};
use super::universe_session::{ended, stopped};
use super::universe_store::UniPool;
use super::universe_waves::Cfg;
use super::{universe_old, universe_unrated};

/// Гасит задачу, когда подъём кончился — и паникой тоже.
struct Gone(AbortHandle);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Подъём службы (см. шапку). Принимает: состояние адаптера, вселенную, толчок задачи циклов, канал найденного, настройки прохода.
/// Возвращает: итог (Ok — рассылка настроек закрыта, Err — почему остановлена) и true — задача службы кончилась сама. Ошибок нет.
pub(super) async fn rise(
    p: Parts,
    u: Universe,
    kick: Arc<Notify>,
    (rx, tx): (Found, mpsc::Sender<Vec<UniPool>>),
    cfg: Cfg,
) -> (GatewayResult<()>, bool) {
    let ctx = p.service_ctx();
    // Якорь вселенной без рынка — закреплённый контракт расчётной монеты (tokens_universe.rs anchor).
    u.tokens.sync(Some(&p.tokens), &anchor(&ctx));
    let gate = u.gate.clone();
    let mut keeper = tokio::spawn(service_pace::gatekeeper(ctx.clone(), p.ctx.pace.clone(), ctx.urgent.clone(), gate));
    let _keeper = Gone(keeper.abort_handle());
    // Решение 616: очередь хода — первому проходу волн; старые пулы — рядом, волны их не ждут.
    let first = u.turn.lock().await;
    let batch = cfg.batch as usize;
    let mut live = tokio::spawn(universe_live::run(p.clone(), u.clone(), kick.clone(), (rx, tx.clone()), cfg.mc, batch));
    let _live = Gone(live.abort_handle());
    // Решение 620 (К6): fell — задача службы кончилась сама; after — сеанс уже завершён (ждать его второй раз нельзя).
    let (res, fell, after) = tokio::select! {
        r = passes(&ctx, &u, &cfg, &kick, &tx, (&u.turn, first)) => (r, false, false),
        _ = universe_old::run(&ctx, &u, &cfg, (&tx, &*kick), &u.turn) => (Ok(()), false, false),
        n = universe_unrated::run(&ctx, &u, &tx, batch) => match n {},
        r = disabled(&ctx, &u) => (r, false, false),
        r = &mut live => (Err(ended(&ctx, "сеанс слушателей", r)), true, true),
        r = &mut keeper => (Err(ended(&ctx, "привратник очереди служб", r)), true, false),
    };
    keeper.abort();
    // Суд С-8-4: отмена сеанса гасит его задачи (Session); снимок графа вселенной снят — циклы прежним путём.
    // С-8-6 (С4-1): ждём сброса старого сеанса — его Drop не погасит running следующего.
    live.abort();
    if !after {
        let _ = live.await;
    }
    stopped(&u, "служба вселенной остановлена");
    (res, fell)
}
