//! Файл: venues/bsc_dex/pools/universe.rs
//! Что делает: решения 563, 570, 572 (этап 2 DEX ↔ DEX, 4.1.4 и 4.1.5 проекта) — служба вселенной пулов площадки:
//! - засев рынком (parts_universe.rs Universe — peer = рыночный реестр) доступен сразу, без запросов к узлу: первый
//!   толчок задачи циклов — при старте службы;
//! - служба работает, только когда заданы и годны: dex_dex.enabled = да (К15а: выключено — ничего не запускается),
//!   dex_dex.universe_rps, dex_dex.universe_batch, cpu.threads_max (Д2: без него счёт перебора не получает яруса
//!   Background), dex.multicall3. Не задано — причина в журнал (dex.universe, settings_wait::until_ok — по разу на
//!   причину) и в состояние службы (экран вселенной), служба ждёт изменения настроек — без перезапуска;
//! - пока работает: задача-привратник очереди служб (node/service_pace.rs gatekeeper) и проход волн
//!   (universe_waves.rs); выключили dex_dex.enabled — проход прерывается (SQLite с местом чтения остаётся);
//! - проход кончился или прервался ошибкой (причина — в журнал и состояние) — ждёт изменения настроек и идёт снова:
//!   перечисление и хвост продолжают с места чтения.
//!
//! Кто вызывает: venue_universe.rs (Venue::dex_universe — ядро зовёт один раз в начале задачи циклов площадки).
//! От чего зависит: parts.rs, parts_universe.rs, node/service_pace.rs, pools/universe_waves.rs, settings_wait.rs.
//! Настройки: dex_dex.enabled, dex_dex.universe_rps, dex_dex.universe_batch, dex.multicall3 [bsc_dex];
//! cpu.threads_max [система].

use std::sync::Arc;

use tokio::sync::Notify;

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::node::{multicall, service_pace};
use super::super::parts::Parts;
use super::super::settings_wait;
use super::universe_waves::{self, Cfg};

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
    loop {
        let read = || {
            ready(&ctx).inspect_err(|e| u.note(|s| s.reason = Some(e.message.clone())))
        };
        let Some(cfg) = settings_wait::until_ok(&ctx, "вселенная пулов DEX ↔ DEX", KIND, read).await else {
            return;
        };
        u.note(|s| s.reason = None);
        let keeper = tokio::spawn(service_pace::gatekeeper(
            ctx.clone(),
            p.ctx.pace.clone(),
            ctx.urgent.clone(),
            gate.clone(),
        ));
        let res = tokio::select! {
            r = universe_waves::run(&ctx, &u, &cfg, &kick) => r,
            r = disabled(&ctx) => r,
        };
        keeper.abort();
        if let Err(e) = res {
            u.note(|s| s.reason = Some(e.message.clone()));
            ctx.log(Level::Warn, KIND, format!("вселенная DEX ↔ DEX: проход прерван: {}", e.message), None).await;
        }
        // Следующий проход — по изменению настроек (перечисление и хвост продолжают с места чтения).
        let mut w = settings_wait::watch(&ctx);
        if w.next().await.is_none() {
            return;
        }
    }
}

/// Ждёт выключения dex_dex.enabled (по изменению настроек). Возвращает: Err с причиной; Ok — рассылка закрыта.
async fn disabled(ctx: &Ctx) -> GatewayResult<()> {
    let mut w = settings_wait::watch(ctx);
    while w.next().await.is_some() {
        if !ctx.flag("dex_dex.enabled").unwrap_or(false) {
            return Err(ctx.err(ErrorCode::NotConfigured, "вселенная DEX ↔ DEX: направление выключено (dex_dex.enabled = нет)"));
        }
    }
    Ok(())
}
