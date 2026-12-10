//! Файл: venues/bsc_dex/node/pace_policy.rs
//! Что делает: читает настройки динамической очереди узла (решение 503) в Dynamic (node/queue.rs) — у площадки
//! окружения (bsc_dex, base_dex и др. — каждая своё, область «вся система + площадка DEX», решение 435):
//!   bsc.node_rps_min, bsc.node_rps_max, bsc.node_rps_step, bsc.node_rps_adjust_ms, bsc.node_latency_norm_ms —
//!   все пять заданы — динамический темп (node/pace_adapt.rs); не задана любая — темп ровно bsc.node_http_rps;
//!   bsc.node_head_age_norm_ms — необязательная норма возраста головы внутри динамики;
//!   bsc.node_demand_window_ms — окно спроса: задана — делёж по спросу (node/queue_demand.rs);
//!   bsc.node_queue_report_ms — период сводки в журнал (node.queue_load); не задана — сводки нет.
//! Кто вызывает: node/pace.rs (wait).
//! От чего зависит: ctx.rs, node/queue.rs, node/pace_adapt.rs.
//! Настройки: перечислены выше.

use std::time::Duration;

use super::super::ctx::Ctx;
use super::pace_adapt::Adapt;
use super::queue::Dynamic;
use crate::gateway::errors::{ErrorCode, GatewayResult};

pub const RPS_MIN: &str = "bsc.node_rps_min";
pub const RPS_MAX: &str = "bsc.node_rps_max";
pub const RPS_STEP: &str = "bsc.node_rps_step";
pub const ADJUST_MS: &str = "bsc.node_rps_adjust_ms";
pub const LATENCY_NORM: &str = "bsc.node_latency_norm_ms";
pub const AGE_NORM: &str = "bsc.node_head_age_norm_ms";
pub const DEMAND_WINDOW: &str = "bsc.node_demand_window_ms";
pub const REPORT_MS: &str = "bsc.node_queue_report_ms";

/// Необязательное целое площадки: не задано или 0 — None. Ошибки: Internal — настройка не читается.
fn opt(ctx: &Ctx, name: &str) -> GatewayResult<Option<u64>> {
    match ctx.settings.integer(name, ctx.at()).map_err(|e| ctx.tag(e)) {
        Ok(0) => Ok(None),
        Ok(v) => Ok(Some(v)),
        Err(e) if e.code == ErrorCode::NotConfigured => Ok(None),
        Err(e) => Err(e),
    }
}

/// Настройки динамики. Принимает: окружение, bsc.node_http_rps. Возвращает: Dynamic. Ошибки: Internal.
pub fn read(ctx: &Ctx, base_rps: u64) -> GatewayResult<Dynamic> {
    let ms = Duration::from_millis;
    let adapt = match (
        opt(ctx, RPS_MIN)?,
        opt(ctx, RPS_MAX)?,
        opt(ctx, RPS_STEP)?,
        opt(ctx, ADJUST_MS)?,
        opt(ctx, LATENCY_NORM)?,
    ) {
        (Some(min), Some(max), Some(step), Some(p), Some(lat)) => Some(Adapt {
            min: min as f64,
            max: max as f64,
            step: step as f64,
            period: ms(p),
            latency_norm: ms(lat),
            age_norm: opt(ctx, AGE_NORM)?.map(|v| v as i64),
        }),
        _ => None,
    };
    Ok(Dynamic {
        base_rps: base_rps as f64,
        adapt,
        window: opt(ctx, DEMAND_WINDOW)?.map(ms),
    })
}

/// Период сводки в журнал. Ошибки: Internal.
pub fn report_every(ctx: &Ctx) -> GatewayResult<Option<Duration>> {
    Ok(opt(ctx, REPORT_MS)?.map(Duration::from_millis))
}
