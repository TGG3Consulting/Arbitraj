//! Файл: venues/bsc_dex/node/service_pace.rs
//! Что делает: решение 570 (этап 2, ветка dexdex/2-universe) — отдельная очередь служб вселенной пулов DEX ↔ DEX к
//! своему узлу и уступка узла сделке:
//! - wait — место в СВОЕЙ очереди служб (Ctx.pace окружения служб — отдельный экземпляр Pace, рыночная очередь его не
//!   видит): темп dex_dex.universe_rps вызовов/с, без долей, без динамики и окна спроса; вес места = число вызовов пачки
//!   (rpc::call_weighted). После выдачи места — уступка: пока у рынка площадки есть запрос Trade в pace::run или запрос
//!   Check на узле (счётчик Ctx.urgent > 0), запрос служб не уходит (решения судьи Г1, Г2, Е3, Ж1);
//! - UrgentGuard — защитник счётчика уступки (Е1): конструктор fetch_add, Drop — fetch_sub; создаётся только в рыночном
//!   окружении (Ctx.service = None) — pace::run: у Trade первой строкой run (до ожидания места), у Check — на время
//!   send каждой попытки. Утечки нет при любом исходе (ответ, ошибка, ошибка wait, повтор 429, отмена, паника);
//! - gatekeeper — одна задача-привратник служб (Е2): ждёт существующее пробуждение рыночной очереди (Pace::woken — одно
//!   закреплённое ожидание между итерациями, review-2 п. 5.1) или
//!   свой таймер шагом одного места очереди служб (1 / universe_rps; к узлу не ходит), смотрит счётчик и будит ждущие
//!   задачи служб своим Notify (ServiceQueue.gate). На рыночной выдаче места — один лишний ждущий, сколько бы задач служб
//!   ни ждало. Шаблон без потери пробуждения: сначала регистрация notified, потом проверка счётчика.
//!
//! Путь рынка: только два атомарных действия на запрос (fetch_add/fetch_sub), без замков и notify (Н13); порядок выдачи
//! рыночных мест от счётчика не зависит — его читает только очередь служб (доказательство — tests/dexdex_service_queue.rs).
//! Сводка своей очереди — журнал node.queue_load_universe за период bsc.node_queue_report_ms (Н11), с «ждём уступки, мс».
//! Кто вызывает: node/pace.rs (wait — ветка ctx.service; run — UrgentGuard), pools/universe_rise.rs (gatekeeper), pools/universe_asleep.rs (last).
//! От чего зависит: ctx.rs, ctx_service.rs (ServiceQueue, Urgent), node/queue.rs (Pace, Dynamic, Shares),
//! node/pace_policy.rs (период сводки), gateway/urgency.rs.
//! Настройки: dex_dex.universe_rps (обязательна для служб: не задана — NotConfigured, запрос не уходит), dex_dex.yield_max_ms
//! (решение 691: предел одного ожидания уступки, необязательна),
//! bsc.node_queue_report_ms (период сводки, необязательна).

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::Urgency;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::ctx_service::{ServiceQueue, Urgent};
use super::queue::{Dynamic, Pace, Shares};

/// Темп очереди служб вселенной, вызовов/с (решение 570).
pub const UNIVERSE_RPS: &str = "dex_dex.universe_rps";

/// Предел одного ожидания уступки, мс (решение 691).
pub const YIELD_MAX: &str = "dex_dex.yield_max_ms";

/// Решение 570 (Е1, Ж1): защитник счётчика уступки — пока жив, очередь служб площадки мест не выдаёт.
pub struct UrgentGuard(Urgent);

impl UrgentGuard {
    /// Защитник, если окружение рыночное (Ctx.service = None) и `on`; иначе None (службы счётчик не держат — иначе ждали
    /// бы сами себя). Принимает: окружение, условие (класс запроса). Ошибок нет.
    pub fn when(ctx: &Ctx, on: bool) -> Option<UrgentGuard> {
        (on && ctx.service.is_none()).then(|| UrgentGuard::new(&ctx.urgent))
    }

    /// Защитник счётчика `u`: +1 сейчас, −1 при Drop. Ошибок нет.
    pub fn new(u: &Urgent) -> UrgentGuard {
        u.fetch_add(1, Ordering::AcqRel);
        UrgentGuard(u.clone())
    }
}

impl Drop for UrgentGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Темп служб dex_dex.universe_rps. Ошибки: NotConfigured — не задана или 0; Internal — не читается.
pub fn rate(ctx: &Ctx) -> GatewayResult<u64> {
    let rps = ctx
        .settings
        .integer(UNIVERSE_RPS, ctx.at())
        .map_err(|e| ctx.tag(e))?;
    if rps == 0 {
        return Err(ctx.not_set(UNIVERSE_RPS, "dex_dex.universe_rps должна быть больше нуля"));
    }
    Ok(rps)
}

tokio::task_local! {
    /// Решение 669: запросы этой работы — после всех ждущих той же очереди.
    static LAST: ();
}

/// Работа, чьи запросы берут место в очереди служб последними: пока в ней ждёт кто-то ещё, они стоят (решение 669 —
/// перепроверка спящих пулов). Возвращает: её итог.
pub async fn last<F: Future>(work: F) -> F::Output {
    LAST.scope((), work).await
}

/// Место в очереди служб на `weight` вызовов и уступка узла рынку (см. шапку). Принимает: окружение служб, его признак
/// (Ctx.service), вес. Ошибки: NotConfigured (dex_dex.universe_rps) — запрос не уходит.
pub async fn wait(ctx: &Ctx, sv: &ServiceQueue, weight: usize) -> GatewayResult<()> {
    let rps = rate(ctx)?;
    let dynm = Dynamic {
        base_rps: rps as f64,
        adapt: None,
        window: None,
    };
    // Ниже фона в очереди только Verify; без своей доли он получает место, когда больше никто не ждёт (node/queue.rs).
    let class = if LAST.try_with(|_| ()).is_ok() { Urgency::Verify } else { Urgency::Background };
    ctx.pace
        .take_calls(class, weight, Shares::default(), dynm)
        .await;
    let waited = yield_to_market(ctx, sv).await;
    sv.waited_us
        .fetch_add(waited.as_micros() as u64, Ordering::Relaxed);
    report(ctx, sv).await;
    Ok(())
}

/// Ждёт, пока счётчик уступки площадки не станет 0 (пробуждение — привратник, ServiceQueue.gate), но не дольше
/// dex_dex.yield_max_ms (решение 691; не задана — без предела): у рынка с тысячами проверок в секунду нуля почти не бывает,
/// и служба стояла часами. Темп служб прежний — его держит очередь. Возвращает: сколько ждали. Ошибок нет.
async fn yield_to_market(ctx: &Ctx, sv: &ServiceQueue) -> Duration {
    let t0 = Instant::now();
    match ctx.int(YIELD_MAX) {
        Ok(ms) => {
            let _ = tokio::time::timeout(Duration::from_millis(ms), quiet(ctx, sv)).await;
        }
        Err(_) => quiet(ctx, sv).await,
    }
    t0.elapsed()
}

/// Ждёт нуля счётчика уступки. Ошибок нет.
async fn quiet(ctx: &Ctx, sv: &ServiceQueue) {
    loop {
        // Сначала регистрация пробуждения, потом проверка — пробуждение между ними не теряется.
        let woke = sv.gate.notified();
        tokio::pin!(woke);
        woke.as_mut().enable();
        if ctx.urgent.load(Ordering::Acquire) == 0 {
            return;
        }
        woke.await;
    }
}

/// Сводка своей очереди служб за период (одна запись на площадку). Ошибок нет: настройка не читается — без сводки.
async fn report(ctx: &Ctx, sv: &ServiceQueue) {
    let Ok(Some(every)) = super::pace_policy::report_every(ctx) else {
        return;
    };
    let Some((text, mut data)) = ctx.pace.report_due(every) else {
        return;
    };
    let ms = sv.waited_us.swap(0, Ordering::Relaxed) / 1000;
    if let Some(o) = data.as_object_mut() {
        o.insert("yield_ms".into(), ms.into());
    }
    let text = format!("Очередь служб вселенной DEX ↔ DEX: {text}; ждём уступки рынку, мс за период: {ms}");
    let venue = ctx.venue();
    let _ = ctx
        .journal
        .write(Level::Info, "node.queue_load_universe", Some(venue.0.as_str()), text, Some(data))
        .await;
}

/// Задача-привратник очереди служб (Е2). Принимает: окружение служб (темп — его настройка), рыночную очередь площадки
/// (её пробуждение), счётчик уступки, Notify служб. Работает до отмены (abort задачи). Ошибок нет: темп не читается —
/// шаг 1 с.
/// Этап 2б (review-2 п. 5.1, суд): ОДНО ожидание рыночного пробуждения держится между итерациями (закреплённый
/// Notified) и пересоздаётся только после срабатывания — при шаге таймера список ждущих Notify рынка не трогается (раньше
/// — снятие и новая регистрация на каждое место: ~universe_rps раз в секунду). Таймер — один interval, пересоздаётся
/// только при смене dex_dex.universe_rps.
pub async fn gatekeeper(ctx: Ctx, market: Pace, urgent: Urgent, gate: Arc<Notify>) {
    let woke = market.woken();
    tokio::pin!(woke);
    woke.as_mut().enable();
    let mut step = Duration::ZERO;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        let now = match rate(&ctx) {
            Ok(rps) => Duration::from_secs_f64(1.0 / rps as f64),
            Err(_) => Duration::from_secs(1),
        };
        // Период interval не может быть нулём (очень большой темп) — не меньше 1 мкс.
        let now = now.max(Duration::from_micros(1));
        if now != step {
            step = now;
            tick = tokio::time::interval_at(tokio::time::Instant::now() + step, step);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        }
        let fired = tokio::select! {
            _ = woke.as_mut() => true,
            _ = tick.tick() => false,
        };
        if fired {
            // Сработавшее ожидание — новое, зарегистрированное ДО проверки счётчика (пробуждение не теряется).
            woke.set(market.woken());
            woke.as_mut().enable();
        }
        if urgent.load(Ordering::Acquire) == 0 {
            gate.notify_waiters();
        }
    }
}
