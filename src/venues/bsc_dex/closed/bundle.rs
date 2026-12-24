//! Файл: venues/bsc_dex/closed/bundle.rs
//! Что делает: решение 627 — бандл из одной транзакции на точный блок: тело eth_sendBundle, подпись запроса, разбор ответа и
//! отправка всем строителям сразу. revertingTxHashes не передаётся: откат строителю включать не разрешено. Ответ «принят» —
//! result не null (Titan, BuilderNet, Quasar, bombora и Eureka отдают bundleHash; result null у Eureka — предел запросов).
//! Кто вызывает: closed/send.rs, venue.rs («Проверить подключение»).
//! От чего зависит: closed/builders.rs, gateway/{http, cycle_guard}.rs, send/{mod, stats}.rs, ctx.rs. Настройки: http.*.
//!
//! X-Flashbots-Signature: адрес:подпись EIP-191 от hex keccak-256 тела — https://buildernet.org/docs/api .

use alloy::signers::{SignerSync, local::PrivateKeySigner};
use alloy_primitives::{Bytes, keccak256};
use futures_util::future::join_all;
use serde_json::{Value, json};

use crate::core::types::ChannelState;
use crate::gateway::contract::ConnectionCheck;
use crate::gateway::errors::{GatewayError, GatewayResult};
use crate::gateway::{cycle_guard, http};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::send::{Dispatched, stats::Stats};
use super::builders::{Builder, Lane};

/// Ответ строителя на бандл.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Accepted,
    Rejected(String),
    /// Ответа нет или он непонятен: бандл мог дойти.
    Unclear(String),
}

/// Тело запроса: одна транзакция, один блок. Ошибок нет.
pub fn body(txs: &[Bytes], block: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "eth_sendBundle", "params": [{"txs": txs, "blockNumber": format!("{block:#x}")}]})
}

/// Разбор ответа. Отказ — только ответ JSON-RPC с error или с result null. Всё остальное — сбой сервера и срок (5xx, 408) с
/// любым телом, код HTTP без JSON-RPC, непонятный текст — «неясно»: бандл мог дойти, и кошелёк ждёт конца целевого блока.
/// Принимает: код HTTP, текст. Ошибок нет.
pub fn reply(status: u16, text: &str) -> Reply {
    if status == 408 || status >= 500 {
        return Reply::Unclear(format!("сбой строителя, HTTP {status}"));
    }
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    if !v["error"].is_null() {
        let e = &v["error"];
        let why = e["message"].as_str().map_or_else(|| e.to_string(), str::to_string);
        return Reply::Rejected(format!("{why} (HTTP {status})"));
    }
    match (v.get("result"), status) {
        (Some(Value::Null), _) => Reply::Rejected("result: null — предел запросов строителя".into()),
        (Some(_), 200..=299) => Reply::Accepted,
        _ => Reply::Unclear(format!("непонятный ответ, HTTP {status}")),
    }
}

/// Один запрос строителю. Err — запрос не начинался (запрет цикла, подпись, пределы http.*).
async fn post(ctx: &Ctx, lane: &Lane, key: Option<&PrivateKeySigner>, body: &Value) -> GatewayResult<Reply> {
    let text = body.to_string();
    let mut limits = ctx.limits()?;
    if let Some(ms) = lane.http_ms {
        limits.head = std::time::Duration::from_millis(ms);
        limits.total = limits.head;
    }
    let mut req = ctx.http.post(&lane.url).header(reqwest::header::CONTENT_TYPE, "application/json");
    if let Some(key) = key.filter(|_| lane.builder.sign) {
        let hash = keccak256(text.as_bytes()).to_string();
        let sig = key.sign_message_sync(hash.as_bytes()).map_err(|_| {
            ctx.err(crate::gateway::errors::ErrorCode::Internal, "подпись запроса строителю не получилась")
        })?;
        req = req.header("X-Flashbots-Signature", format!("{}:{sig}", key.address()));
    }
    cycle_guard::before_post()?;
    let out = match http::exchange(req.body(text), limits).await {
        Ok((status, text)) => {
            // Подписанная транзакция в запись не идёт (как send/ready.rs record).
            let line = json!({"channel": lane.builder.id, "block": body["params"][0]["blockNumber"], "status": status.as_u16(), "reply": text});
            ctx.raw.write(&ctx.venue().0, &format!("send_{}", lane.builder.id), &line.to_string());
            reply(status.as_u16(), &text)
        }
        Err(f) => Reply::Unclear(f.text(&limits)),
    };
    Ok(out)
}

/// Отправляет бандл всем строителям на каждый из блоков. Принимает: окружение, счётчики каналов, полосы, подписант,
/// транзакцию, первый и последний блок. Возвращает: кто принял и кто не ответил ясно (хотя бы на один из блоков); причины
/// отказов — в журнал. Ошибки: ни один запрос не начинался.
pub async fn dispatch(
    ctx: &Ctx,
    stats: &Stats,
    lanes: &[Lane],
    key: &PrivateKeySigner,
    raw: &Bytes,
    (first, last): (u64, u64),
) -> GatewayResult<Dispatched> {
    let bodies: Vec<Value> = (first..=last).map(|b| body(std::slice::from_ref(raw), b)).collect();
    let jobs = lanes.iter().map(|lane| {
        let bodies = &bodies;
        async move {
            let began = std::time::Instant::now();
            let all = join_all(bodies.iter().map(|b| post(ctx, lane, Some(key), b))).await;
            (lane.builder.id, u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX), all)
        }
    });
    let (mut out, mut why, mut stopped, mut started) = (Dispatched::default(), Vec::new(), None::<GatewayError>, false);
    for (id, ms, all) in join_all(jobs).await {
        out.ms.push((id.to_string(), ms));
        let mut replies = Vec::new();
        for r in all {
            match r {
                Ok(r) => replies.push(r),
                Err(e) => stopped = Some(e),
            }
        }
        started |= !replies.is_empty();
        let bad = replies.iter().find_map(|r| match r {
            Reply::Rejected(t) | Reply::Unclear(t) => Some(t.clone()),
            Reply::Accepted => None,
        });
        if replies.contains(&Reply::Accepted) {
            out.accepted.push(id.to_string());
        } else if replies.iter().any(|r| matches!(r, Reply::Unclear(_))) {
            out.uncertain.push(id.to_string());
        }
        stats.update(id, |s| {
            if bad.is_none() && !replies.is_empty() {
                (s.sent, s.state) = (s.sent + 1, ChannelState::Ready);
            } else if let Some(reason) = &bad {
                (s.rejected, s.state) = (s.rejected + 1, ChannelState::Failing { reason: reason.clone() });
            }
        });
        if let Some(t) = bad {
            why.push(format!("{id}: {t}"));
        }
    }
    if !why.is_empty() {
        ctx.log(Level::Warn, "send.channel_rejected", format!("Бандл на блоки {first}–{last}: {}", why.join("; ")), None).await;
    }
    match stopped {
        Some(e) if !started => Err(e),
        _ => Ok(out),
    }
}

/// «Проверить подключение» строителя: пустой бандл на прошедший блок — ничего не исполняет, строитель должен ответить по
/// JSON-RPC. Принимает: окружение, строителя. Ошибок нет: причина — в тексте.
pub async fn check(ctx: &Ctx, builder: &'static Builder) -> ConnectionCheck {
    let lane = match builder.lane(ctx) {
        Ok(l) => l,
        Err(details) => return ConnectionCheck { ok: false, details },
    };
    let title = builder.title;
    match post(ctx, &lane, None, &body(&[], 1)).await {
        Ok(Reply::Accepted) => ConnectionCheck { ok: true, details: format!("Подключено: {title} принял запрос") },
        Ok(Reply::Rejected(t)) => {
            ConnectionCheck { ok: true, details: format!("Подключено: {title} ответил на пустой бандл — «{t}»") }
        }
        Ok(Reply::Unclear(t)) => ConnectionCheck { ok: false, details: t },
        Err(e) => ConnectionCheck { ok: false, details: e.message },
    }
}

#[cfg(test)]
#[path = "bundle_tests.rs"]
mod tests;
