//! Файл: venues/bsc_dex/pools/universe_rise.rs
//! Что делает: один подъём службы вселенной DEX ↔ DEX — от готовых настроек до остановки: привратник очереди служб, сеанс слушателей,
//! проходы волн, обход старых пулов, перепроверка спящих (universe_asleep.rs). Отдельно от pools/universe.rs, потому что подъём идёт в среде, выбранной на этом подъёме
//! (решение 640-а: своя, если задана dex_dex.runtime_threads, иначе основная), а ожидание настроек — всегда в основной.
//! Подъём всегда идёт отдельной задачей (apart): его паника не кончает службу, она поднимется снова. Привратник и сеанс упавшего подъёма
//! погашены, а новый сеанс ждёт, пока прежний сброшен до конца (Universe.alive).
//! Кто вызывает: pools/universe.rs (run).
//! От чего зависит: parts.rs, parts_universe.rs, tokens_universe.rs, node/service_pace.rs, pools/{universe, universe_live, universe_old,
//! universe_unrated, universe_session}.rs.
//! Настройки: через вызываемые.

use std::future::Future;
use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};
use tokio::task::AbortHandle;

use crate::gateway::errors::GatewayResult;
use crate::settings::live::Watch;

use super::super::ctx::Ctx;
use super::super::node::service_pace;
use super::super::parts::Parts;
use super::super::parts_universe::Universe;
use super::super::tokens_universe::anchor;
use super::universe::{disabled, passes};
use super::universe_live::{self, Found};
use super::universe_session::{ended, stopped};
use super::universe_store::UniPool;
use super::universe_waves::Cfg;
use super::{universe_asleep, universe_old, universe_unrated};

/// Гасит задачу, когда подъём кончился — и паникой тоже.
struct Gone(AbortHandle);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Работа `work` отдельной задачей в среде `rt`; служба снята — снята и она. Возвращает: её итог; упала — причину и true («кончилась
/// сама»), признаки службы сняты. Ошибок нет.
pub async fn apart(
    rt: &Handle,
    ctx: &Ctx,
    u: &Universe,
    work: impl Future<Output = (GatewayResult<()>, bool)> + Send + 'static,
) -> (GatewayResult<()>, bool) {
    let task = rt.spawn(work);
    let _task = Gone(task.abort_handle());
    task.await.unwrap_or_else(|e| {
        stopped(u, "служба вселенной упала");
        (Err(ended(ctx, "подъём службы", Err(e))), true)
    })
}

/// Подъём службы (см. шапку). Принимает: состояние адаптера, вселенную, толчок задачи циклов, канал найденного, настройки прохода, подписку
/// на настройки, взятую до их чтения.
/// Возвращает: итог (Ok — рассылка настроек закрыта, Err — почему остановлена) и true — задача службы кончилась сама. Ошибок нет.
pub(super) async fn rise(
    p: Parts,
    u: Universe,
    kick: Arc<Notify>,
    (rx, tx): (Found, mpsc::Sender<Vec<UniPool>>),
    cfg: Cfg,
    changes: Watch,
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
        n = universe_asleep::run(&p, &ctx, &u, (cfg.mc, batch), &tx) => match n {}, // решение 669
        r = disabled(&ctx, &u, changes) => (r, false, false),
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
