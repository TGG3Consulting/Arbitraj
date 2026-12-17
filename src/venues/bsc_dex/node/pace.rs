//! Файл: venues/bsc_dex/node/pace.rs
//! Что делает: темп запросов к узлу BSC по HTTP. Каждый запрос занимает своё время в общей очереди: не чаще
//! bsc.node_http_rps вызовов в секунду (пачка JSON-RPC из N вызовов — N мест: провайдер считает каждый вызов).
//! Так первый проход проверок (сотни монет сразу) идёт ровно, а не залпом. Ответ «превышен лимит» (HTTP 429,
//! ErrorCode::RateLimited) — по правилу шлюза venue.rate_limited (gateway/rules.rs: сначала правило площадки
//! bsc_dex, потом общее): Retry { attempts, pause_ms } — вся очередь узла ждёт pause_ms, запрос повторяется, не
//! больше attempts раз; другого правила или его нет — ошибка уходит вызывающему (проверка «не выполнена», не вердикт).
//! Срочность (решение 61): очередь со строгим порядком классов и гарантированной долей фона — node/queue.rs,
//! классы — gateway/urgency.rs.
//! Решение 570 (этап 2): окружение служб вселенной DEX ↔ DEX (Ctx.service) — своя очередь node/service_pace.rs (ветка
//! wait); run держит счётчик уступки узла (UrgentGuard): Trade — с входа в run, Check — на время send.
//! Кто вызывает: node/rpc.rs (call_raw, call_weighted, batch); правило — ещё directory/limit.rs (индексатор).
//! От чего зависит: ctx.rs, node/queue.rs, gateway/urgency.rs, gateway/rules.rs, gateway/calc_meter.rs (решение 129:
//! ожидание очереди и время запроса — в счётчик расчёта кандидата), node/req_trail.rs (решение 313: те же времена по
//! каждому запросу — замеру перечитывания пула по событию), storage/rules.rs.
//! Задача settle-base-verify: доля класса Verify (цикл сверки с квотером) — bsc.node_verify_share_pct (verify_class).
//! Решение 501 (Р22): bsc.node_starve_guard_ms — строгий приоритет Trade с предохранителем от голодания (node/queue.rs).
//! Решение 503 (динамическая очередь узла): темп по здоровью узла и делёж мест по спросу — настройки читает
//! node/pace_policy.rs, место — Pace::take_calls (время места по действующему темпу); время ответа узла и 429 —
//! замеры темпа (note_latency, note_limited); сводка нагрузки в журнал node.queue_load раз в bsc.node_queue_report_ms.
//! bsc.node_http_rps остаётся обязательной: темп без динамики и стартовый темп динамики.
//! Настройки: bsc.node_http_rps, bsc.node_verify_share_pct, bsc.node_starve_guard_ms (необязательные), bsc.node_background_share_pct (вся система + площадка DEX — решение 435; не задана — строгий порядок без доли
//! фона); правила шлюза для RateLimited.
//!
//! HTTP 429 Too Many Requests — RFC 6585, раздел 4 (https://www.rfc-editor.org/rfc/rfc6585#section-4).

use std::time::Duration;

use crate::gateway::calc_meter::{self, Source};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::rules::{RuleAction, pick_rule};
use crate::gateway::urgency::{self, Urgency};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
pub use super::queue::Pace;
use super::queue::Shares;

/// Доля фона в очереди узла (решение 61).
pub const BACKGROUND_SHARE: &str = "bsc.node_background_share_pct";
/// Доля цикла сверки с квотером (класс Verify, задача settle-base-verify).
pub const VERIFY_SHARE: &str = "bsc.node_verify_share_pct";
/// Предохранитель строгого приоритета Trade, мс (решение 501, Р22).
pub const STARVE_GUARD: &str = "bsc.node_starve_guard_ms";

/// Ждёт своей очереди на `weight` вызовов с классом текущей задачи (gateway/urgency.rs) и долей фона
/// bsc.node_background_share_pct (не задана — строгий порядок, node/queue.rs).
/// Ошибки: NotConfigured (bsc.node_http_rps не задана) — запрос не уходит; Internal — доля не читается.
pub async fn wait(ctx: &Ctx, weight: usize) -> GatewayResult<()> {
    // Решение 570: окружение служб вселенной DEX ↔ DEX — своя очередь (node/service_pace.rs); у рынка service = None.
    if let Some(sv) = &ctx.service {
        return super::service_pace::wait(ctx, sv, weight).await;
    }
    let rps = ctx
        .settings
        .integer("bsc.node_http_rps", ctx.at())
        .map_err(|e| ctx.tag(e))?;
    if rps == 0 {
        let m = "bsc.node_http_rps должна быть больше нуля";
        return Err(ctx.not_set("bsc.node_http_rps", m));
    }
    let dynm = super::pace_policy::read(ctx, rps)?;
    let share = Shares {
        background: share_pct(ctx, BACKGROUND_SHARE)?,
        verify: share_pct(ctx, VERIFY_SHARE)?,
        grace: starve_guard(ctx)?,
    };
    ctx.pace.take_calls(urgency::current(), weight, share, dynm).await;
    // Решение 503: сводка нагрузки очереди — одна запись на площадку за период, без запросов к узлу.
    if let Some(every) = super::pace_policy::report_every(ctx)?
        && let Some((text, data)) = ctx.pace.report_due(every)
    {
        let venue = ctx.venue();
        let _ = ctx
            .journal
            .write(Level::Info, "node.queue_load", Some(venue.0.as_str()), text, Some(data))
            .await;
    }
    Ok(())
}

/// Доля мест очереди, % (не задана — 0). Ошибки: Internal — настройка не читается.
fn share_pct(ctx: &Ctx, name: &str) -> GatewayResult<f64> {
    match ctx.settings.decimal(name, ctx.at()).map_err(|e| ctx.tag(e)) {
        Ok(p) => Ok(rust_decimal::prelude::ToPrimitive::to_f64(&p).unwrap_or(0.0)),
        Err(e) if e.code == ErrorCode::NotConfigured => Ok(0.0),
        Err(e) => Err(e),
    }
}

/// Предохранитель строгого приоритета Trade (решение 501): bsc.node_starve_guard_ms; не задана или 0 — None (очередь как
/// по решению 61). Ошибки: Internal — настройка не читается.
fn starve_guard(ctx: &Ctx) -> GatewayResult<Option<Duration>> {
    match ctx.settings.integer(STARVE_GUARD, ctx.at()).map_err(|e| ctx.tag(e)) {
        Ok(0) => Ok(None),
        Ok(ms) => Ok(Some(Duration::from_millis(ms))),
        Err(e) if e.code == ErrorCode::NotConfigured => Ok(None),
        Err(e) => Err(e),
    }
}

/// Класс срочности цикла сверки с квотером (задача settle-base-verify): задана bsc.node_verify_share_pct больше 0 —
/// Verify (ниже фона, своя гарантированная доля, node/queue.rs); не задана, 0 или не читается — Background, как
/// раньше. Ошибок нет.
pub fn verify_class(ctx: &Ctx) -> Urgency {
    match share_pct(ctx, VERIFY_SHARE) {
        Ok(v) if v > 0.0 => Urgency::Verify,
        _ => Urgency::Background,
    }
}

/// Запрос к узлу с темпом и правилом шлюза на RateLimited. Принимает: число вызовов в запросе, сам запрос.
/// Возвращает: его ответ. Ошибки: как у запроса; NotConfigured (темп); сбой чтения правил — исходная ошибка.
pub async fn run<T, F, Fut>(ctx: &Ctx, weight: usize, send: F) -> GatewayResult<T>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = GatewayResult<T>>,
{
    // Решение 570 (Е1, Ж1): Trade держит уступку узла службам вселенной с входа в run до выхода при любом исходе;
    // Check — только пока запрос на узле (ниже). У служб (service = Some) защитника нет. На пути рынка — два атомарных
    // действия на запрос, выдача рыночных мест от счётчика не зависит (tests/dexdex_service_queue.rs).
    let class = urgency::current();
    let _trade = super::service_pace::UrgentGuard::when(ctx, class == Urgency::Trade);
    let mut tries = 0u32;
    loop {
        // Решение 129: ожидание очереди и время запроса — в счётчик расчёта кандидата (gateway/calc_meter.rs).
        let t0 = std::time::Instant::now();
        wait(ctx, weight).await?;
        let t1 = std::time::Instant::now();
        let res = {
            let _check = super::service_pace::UrgentGuard::when(ctx, class == Urgency::Check);
            send().await
        };
        let send_took = t1.elapsed();
        // Решение 503: время ответа узла — замер здоровья для динамического темпа.
        ctx.pace.note_latency(send_took);
        calc_meter::record(Source::Node, weight, t1 - t0, send_took);
        // Решение 313: тот же запрос отдельной строкой — замеру перечитывания пула по событию (node/req_trail.rs).
        super::req_trail::record(weight, t1 - t0, send_took);
        let err = match res {
            Err(e) if e.code == ErrorCode::RateLimited => {
                ctx.pace.note_limited();
                e
            }
            other => return other,
        };
        match retry_rule(ctx).await {
            Some((attempts, pause_ms)) if tries < attempts => {
                tries += 1;
                ctx.pace.hold(Duration::from_millis(pause_ms));
            }
            _ => return Err(err),
        }
    }
}

/// Правило шлюза на RateLimited для bsc_dex: (повторов, пауза мс), если это Retry. None — правила нет, оно другое
/// или правила не прочитались. Ошибок нет.
pub(crate) async fn retry_rule(ctx: &Ctx) -> Option<(u32, u64)> {
    let rules = crate::storage::rules::list(ctx.journal.db()).await.ok()?;
    match pick_rule(&rules, ErrorCode::RateLimited, Some(&ctx.venue()))?.action {
        RuleAction::Retry { attempts, pause_ms } => Some((attempts, pause_ms)),
        _ => None,
    }
}
