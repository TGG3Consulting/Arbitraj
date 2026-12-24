//! Файл: venues/bsc_dex/pools/universe.rs
//! Что делает: решения 563, 570, 572 (этап 2 DEX ↔ DEX, 4.1.4 и 4.1.5 проекта) — служба вселенной пулов площадки:
//! - засев рынком (parts_universe.rs Universe — peer = рыночный реестр) доступен сразу, без запросов к узлу: первый
//!   толчок задачи циклов — при старте службы;
//! - служба работает, только когда заданы и годны: dex_dex.enabled = да (К15а: выключено — ничего не запускается),
//!   dex_dex.universe_rps, dex_dex.universe_batch, dex_dex.follow_wait_max_ms (С-2б-5), cpu.threads_max (Д2: без него счёт перебора не получает яруса
//!   Background), dex.multicall3. Не задано — причина в журнал (dex.universe, settings_wait::until_ok — по разу на
//!   причину) и в состояние службы (экран вселенной), служба ждёт изменения настроек — без перезапуска;
//! - пока работает: задача-привратник очереди служб (node/service_pace.rs gatekeeper), сеанс слушателей вселенной
//!   (universe_live.rs: голова и лента — общие с рынком или свои, задачи проверок, предотбор и подключение найденного),
//!   проходы волн (universe_waves.rs) и рядом с ними — обход старых пулов (universe_old.rs, решение 616); выключили
//!   dex_dex.enabled — всё останавливается (SQLite остаётся);
//! - проход кончился — следующий по изменению настроек; прервался ошибкой (причина — в журнал и состояние) — и через
//!   dex.verify_retry_s: перечисление и хвост продолжают с места чтения;
//! - решение 620 (К6): сеанс слушателей или привратник кончились сами (паника, выход) — служба не ждёт смены настроек:
//!   причина в журнал и состояние, остановка (циклы — прежним путём), пауза dex.verify_retry_s, новый круг;
//! - якорь вселенной без рынка — закреплённый контракт расчётной монеты (tokens_universe.rs anchor).
//!
//! Кто вызывает: venue_universe.rs (Venue::dex_universe — ядро зовёт один раз в начале задачи циклов площадки).
//! От чего зависит: parts.rs, parts_universe.rs, tokens_universe.rs, node/service_pace.rs, pools/{universe_waves,
//! universe_live, universe_old}.rs, settings_wait.rs.
//! Настройки: dex_dex.enabled, dex_dex.universe_rps, dex_dex.universe_batch, dex_dex.follow_wait_max_ms,
//! dex.multicall3 [bsc_dex];
//! dex.verify_retry_s [bsc_dex]; cpu.threads_max [система].

use std::sync::Arc;

use tokio::sync::{MutexGuard, Notify, mpsc};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::{multicall, service_pace};
use super::super::parts::Parts;
use super::super::settings_wait;
use super::universe_live::{self, Found};
use super::universe_old;
use super::universe_session::{ended, stopped};
use super::universe_store::UniPool;
use super::universe_waves::{self, Cfg};
use super::super::parts_universe::Universe;

/// Вид записей журнала службы.
pub const KIND: &str = "dex.universe";

/// Годна ли служба к работе (см. шапку). Возвращает: настройки прохода. Ошибки: NotConfigured — что не задано или
/// выключено (текст — для журнала и экрана).
pub fn ready(ctx: &Ctx) -> GatewayResult<Cfg> {
    if !ctx.flag("dex_dex.enabled").unwrap_or(false) {
        return Err(ctx.not_set("dex_dex.enabled", "вселенная DEX ↔ DEX: направление выключено (dex_dex.enabled = нет)"));
    }
    service_pace::rate(ctx)?;
    let batch = ctx.int("dex_dex.universe_batch")?;
    if batch == 0 {
        return Err(ctx.not_set("dex_dex.universe_batch", "dex_dex.universe_batch должна быть больше нуля"));
    }
    // Этап 2б (С-2б-5): срок ожидания рынка последователем — без него служба не стартует (срока «по умолчанию» нет).
    super::super::node::receipts_follow::follow_wait_ms(ctx)?;
    match ctx.settings.integer("cpu.threads_max", ctx.at()) {
        Ok(n) if n > 0 => {}
        _ => {
            let why = "вселенная DEX ↔ DEX не стартует без cpu.threads_max: перебору кругов нужен ярус Background";
            return Err(ctx.not_set("cpu.threads_max", why));
        }
    }
    let mc = multicall::address(ctx)
        .ok_or_else(|| ctx.not_set("dex.multicall3", "вселенная DEX ↔ DEX читает пулы пачками Multicall3"))?;
    Ok(Cfg { mc, batch })
}

/// Служба вселенной площадки (см. шапку). Принимает: состояние адаптера, толчок задачи циклов. Работает, пока жива
/// рассылка настроек. Ошибок нет (причины — в журнал и состояние службы).
pub async fn run(p: Parts, kick: Arc<Notify>) {
    let u = p.universe();
    let ctx = p.service_ctx();
    let gate = ctx.service.as_ref().map(|s| s.gate.clone()).unwrap_or_default();
    u.note(|s| {
        s.seeded = u.reg.peer().map_or(0, |m| m.refs().len());
        s.own = u.reg.snapshot().len();
    });
    // Засев рынком — сразу (без узла): задача циклов строит граф вселенной.
    kick.notify_one();
    // Канал найденного: волны, хвост и наблюдатель пишут, сеанс слушателей читает (предотбор, подключение).
    let (tx, rx) = mpsc::channel::<Vec<UniPool>>(16);
    let rx: Found = Arc::new(tokio::sync::Mutex::new(rx));
    loop {
        let read = || {
            ready(&ctx).inspect_err(|e| u.note(|s| s.reason = Some(e.message.clone())))
        };
        let Some(cfg) = settings_wait::until_ok(&ctx, "вселенная пулов DEX ↔ DEX", KIND, read).await else {
            return;
        };
        u.note(|s| s.reason = None);
        // Якорь вселенной без рынка — закреплённый контракт расчётной монеты (tokens_universe.rs anchor).
        u.tokens.sync(Some(&p.tokens), &super::super::tokens_universe::anchor(&ctx));
        let mut keeper = tokio::spawn(service_pace::gatekeeper(
            ctx.clone(),
            p.ctx.pace.clone(),
            ctx.urgent.clone(),
            gate.clone(),
        ));
        let mut live = tokio::spawn(universe_live::run(
            p.clone(),
            u.clone(),
            kick.clone(),
            (rx.clone(), tx.clone()),
            cfg.mc,
            cfg.batch as usize,
        ));
        // Решение 616: очередь хода занята первым проходом волн; обход старых пулов — рядом, волны его не ждут.
        let turn = universe_old::Turn::default();
        let first = turn.lock().await;
        // Решение 620 (К6): fell — задача службы кончилась сама; after — сеанс уже завершён (ждать его второй раз нельзя).
        let (res, fell, after) = tokio::select! {
            r = passes(&ctx, &u, &cfg, &kick, &tx, (&turn, first)) => (r, false, false),
            _ = universe_old::run(&ctx, &u, &cfg, (&tx, &*kick), &turn) => (Ok(()), false, false),
            r = disabled(&ctx) => (r, false, false),
            r = &mut live => (Err(ended(&ctx, "сеанс слушателей", r)), true, true),
            r = &mut keeper => (Err(ended(&ctx, "привратник очереди служб", r)), true, false),
        };
        keeper.abort();
        // Суд С-8-4: отмена сеанса гасит его задачи (universe_session.rs Session); служба не работает, снимок графа
        // вселенной снят — готовность (universe_ready.rs) ведёт циклы прежним путём. С-8-6 (С4-1): ждём сброса старого
        // сеанса (abort только просит отмены) — его Drop не погасит running следующего сеанса.
        live.abort();
        if !after {
            let _ = live.await;
        }
        stopped(&u, "служба вселенной остановлена");
        match res {
            Ok(()) => return,
            Err(e) => {
                u.note(|s| s.reason = Some(e.message.clone()));
                ctx.log(Level::Warn, KIND, format!("вселенная DEX ↔ DEX: остановлена: {}", e.message), None).await;
            }
        }
        if fell {
            let mut w = settings_wait::watch(&ctx);
            if !universe_old::pause(&ctx, &mut w, true).await {
                return;
            }
        }
    }
}

/// Проходы волн: проход; затем — следующий по изменению настроек (в том числе во время прохода), а после сбоя (узел,
/// база) — и через dex.verify_retry_s (место чтения сохранено, продолжает; universe_old.rs pause). Конец каждого прохода —
/// пустой кусок в канал найденного. `turn` — очередь хода и её замок первого прохода. Возвращает: Ok — рассылка настроек
/// закрыта. Ошибок нет (сбой прохода — в журнал и состояние).
async fn passes(
    ctx: &Ctx,
    u: &Universe,
    cfg: &Cfg,
    kick: &Arc<Notify>,
    tx: &mpsc::Sender<Vec<UniPool>>,
    (turn, first): (&universe_old::Turn, MutexGuard<'_, ()>),
) -> GatewayResult<()> {
    let mut first = Some(first);
    loop {
        let held = match first.take() {
            Some(g) => g,
            None => turn.lock().await,
        };
        let mut w = settings_wait::watch(ctx);
        let failed = match universe_waves::run(ctx, u, cfg, kick, tx).await {
            Ok(()) => false,
            Err(e) => {
                u.note(|s| s.reason = Some(e.message.clone()));
                ctx.log(Level::Warn, KIND, format!("вселенная DEX ↔ DEX: проход прерван: {}", e.message), None).await;
                true
            }
        };
        let _ = tx.send(Vec::new()).await;
        drop(held);
        if !universe_old::pause(ctx, &mut w, failed).await {
            return Ok(());
        }
    }
}

/// Ждёт выключения dex_dex.enabled, снятия dex_dex.follow_wait_max_ms или смены якоря (579 эт. 3, М4) — по изменению
/// настроек. Возвращает: Err с причиной; Ok — рассылка закрыта.
async fn disabled(ctx: &Ctx) -> GatewayResult<()> {
    let mut w = settings_wait::watch(ctx);
    // Решение 579, этап 3 (суд М4): якорь сменился (dex.settlement_contract) — сеанс пересобирается: Pools сеанса берут
    // новый якорь (tokens_universe.rs pin_anchor), место чтения сохранено.
    let anchor = |c: &Ctx| super::super::tokens_universe::anchor(c).first().and_then(|a| a.contract);
    let was = anchor(ctx);
    while w.next().await.is_some() {
        if anchor(ctx) != was {
            return Err(ctx.err(ErrorCode::StaleData, "вселенная DEX ↔ DEX: сменился якорь (dex.settlement_contract) — сеанс пересобирается"));
        }
        if !ctx.flag("dex_dex.enabled").unwrap_or(false) {
            return Err(ctx.err(ErrorCode::NotConfigured, "вселенная DEX ↔ DEX: направление выключено (dex_dex.enabled = нет)"));
        }
        // С-2б-5: срок ожидания рынка сняли на ходу — служба останавливается и ждёт его (ready).
        super::super::node::receipts_follow::follow_wait_ms(ctx)?;
    }
    Ok(())
}
