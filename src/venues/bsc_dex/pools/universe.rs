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
//!   проходы волн (universe_waves.rs) и рядом с ними — обход старых пулов (universe_old.rs, universe_unrated.rs); выключили
//!   dex_dex.enabled — всё останавливается (SQLite остаётся);
//! - проход кончился — следующий по изменению настроек; прервался ошибкой (причина — в журнал и состояние) — и через
//!   dex.verify_retry_s: перечисление и хвост продолжают с места чтения;
//! - решение 620 (К6): сеанс слушателей или привратник кончились сами (паника, выход) — служба не ждёт смены настроек:
//!   причина в журнал и состояние, остановка (циклы — прежним путём), пауза dex.verify_retry_s, новый круг;
//! - якорь вселенной без рынка — закреплённый контракт расчётной монеты (tokens_universe.rs anchor).
//!
//! Кто вызывает: venue_universe.rs (Venue::dex_universe — ядро зовёт один раз в начале задачи циклов площадки).
//! От чего зависит: parts.rs, parts_universe.rs, uni_runtime.rs, tokens_universe.rs, node/service_pace.rs,
//! pools/{universe_rise, universe_waves, universe_old}.rs, settings_wait.rs.
//! Настройки: dex_dex.enabled, dex_dex.universe_rps, dex_dex.universe_batch, dex_dex.follow_wait_max_ms,
//! dex.multicall3, dex.verify_retry_s [bsc_dex]; cpu.threads_max [система].

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::runtime::Handle;
use tokio::sync::{MutexGuard, Notify, mpsc};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::live::Watch;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::{multicall, service_pace};
use super::super::parts::Parts;
use super::super::settings_wait;
use super::super::uni_runtime;
use super::universe_live::Found;
use super::universe_old;
use super::universe_rise::{apart, rise};
use super::universe_sides;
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
    u.note(|s| {
        s.seeded = u.reg.peer().map_or(0, |m| m.refs().len());
        s.own = u.reg.snapshot().len();
    });
    kick.notify_one(); // засев рынком — сразу (без узла): задача циклов строит граф вселенной
    // Канал найденного: волны, хвост и наблюдатель пишут, сеанс слушателей читает (предотбор, подключение).
    let (tx, rx) = mpsc::channel::<Vec<UniPool>>(16);
    let rx: Found = Arc::new(tokio::sync::Mutex::new(rx));
    loop {
        // Подписка — до чтения настроек: изменение, пришедшее за время подъёма, увидит disabled.
        let w = settings_wait::watch(&ctx);
        let read = || {
            ready(&ctx).inspect_err(|e| u.note(|s| s.reason = Some(e.message.clone())))
        };
        let Some(cfg) = settings_wait::until_ok(&ctx, "вселенная пулов DEX ↔ DEX", KIND, read).await else {
            return;
        };
        u.note(|s| s.reason = None);
        // Решение 640-а: среда выбирается на каждом подъёме (uni_runtime.rs) — число потоков можно задать и после запуска бота.
        let (rt, parts) = match uni_runtime::enter(&p) {
            Ok(Some(own)) => own,
            Ok(None) => (Handle::current(), p.clone()),
            Err(why) => {
                let msg = format!("вселенная DEX ↔ DEX: своя среда не создана ({why}) — служба идёт в основной");
                ctx.log(Level::Error, KIND, msg, None).await;
                (Handle::current(), p.clone())
            }
        };
        let up = rise(parts, u.clone(), kick.clone(), (rx.clone(), tx.clone()), cfg, w);
        let (res, fell) = apart(&rt, &ctx, &u, up).await;
        u.unrated.reset(&rx, &tx).await;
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

/// Проходы волн: проход, пустой кусок в канал найденного; следующий — по изменению настроек (и во время прохода), после
/// сбоя — и через dex.verify_retry_s (universe_old.rs pause). `turn` — очередь хода и её замок первого прохода. Возвращает:
/// Ok — рассылка настроек закрыта. Ошибок нет (сбой прохода — в журнал и состояние).
pub(super) async fn passes(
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
        u.unrated.passed();
        if !universe_old::pause(ctx, &mut w, failed).await {
            return Ok(());
        }
    }
}

/// Ждёт выключения dex_dex.enabled, снятия dex_dex.follow_wait_max_ms, смены якоря (579 эт. 3, М4) или, пока сеанс не начат,
/// числа потоков своей среды (640-а) — по изменению настроек. Возвращает: Err с причиной; Ok — рассылка закрыта.
pub(super) async fn disabled(ctx: &Ctx, u: &Universe, mut w: Watch) -> GatewayResult<()> {
    // Решение 579, этап 3 (суд М4): якорь сменился (dex.settlement_contract) — сеанс пересобирается: Pools сеанса берут
    // новый якорь (tokens_universe.rs pin_anchor), место чтения сохранено.
    let anchor = |c: &Ctx| super::super::tokens_universe::anchor(c).first().and_then(|a| a.contract);
    let (was, hubs) = (anchor(ctx), universe_sides::hubs(ctx));
    // Решение 640-б: шаг курса задан, а чего-то не хватает — всё по-прежнему, причина — в журнал, один раз на причину.
    let mut said = None;
    universe_sides::say(ctx, &mut said).await;
    while w.next().await.is_some() {
        if anchor(ctx) != was {
            return Err(ctx.err(ErrorCode::StaleData, "вселенная DEX ↔ DEX: сменился якорь (dex.settlement_contract) — сеанс пересобирается"));
        }
        // Решение 640-б: встречный пула — хаб; сменился их список или курс с шагом — пулы подключаются заново.
        if universe_sides::hubs(ctx) != hubs {
            return Err(ctx.err(ErrorCode::StaleData, "вселенная DEX ↔ DEX: сменились хабы или курс с шагом — сеанс пересобирается"));
        }
        universe_sides::say(ctx, &mut said).await;
        if !ctx.flag("dex_dex.enabled").unwrap_or(false) {
            return Err(ctx.err(ErrorCode::NotConfigured, "вселенная DEX ↔ DEX: направление выключено (dex_dex.enabled = нет)"));
        }
        if !u.running.load(Ordering::Acquire) && !uni_runtime::here() && uni_runtime::wanted(ctx).is_some() {
            return Err(ctx.err(ErrorCode::StaleData, "задана dex_dex.runtime_threads, сеанс ещё не начат — подъём в своей среде"));
        }
        // С-2б-5: срок ожидания рынка сняли на ходу — служба останавливается и ждёт его (ready).
        super::super::node::receipts_follow::follow_wait_ms(ctx)?;
    }
    Ok(())
}
