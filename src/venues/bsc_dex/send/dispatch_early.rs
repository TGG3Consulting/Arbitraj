//! Файл: venues/bsc_dex/send/dispatch_early.rs
//! Что делает: решение 497 (spec-K-v8 К-4) — отправка в несколько каналов не ждёт медленный канал: полосы каналов идут
//! своими задачами, возврат — после первого «принят» (до этого собранные ответы разбираются как раньше,
//! mod.rs classify); остальные полосы фоном по приходу ответа дописывают счётчики, журнал (send.channel_rejected, как
//! classify; send.channel_late — позднее «принят») и ручку полос Accepted (принявшие, неясные, ещё ждут). Все каналы
//! отказали — ждём всех и прежняя проверка решения 154 (send/absent.rs). Таймаут полосы — channel.http_timeout_ms
//! или http.timeout_ms (send/ready.rs).
//! Кто вызывает: send/mod.rs dispatch (несколько каналов, без условия пулов секвенсора) и dispatch_slice (бандл графа
//! и цикла DEX ↔ DEX, аудит 3B B1 — slice).
//! От чего зависит: send/mod.rs (attempt, classify, Dispatched), send/ready.rs (Ready: Clone), tokio.
//! Настройки: нет своих.

use std::sync::{Arc, Mutex};

use alloy_primitives::Bytes;

use crate::core::types::SendMethod;
use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::ready::Ready;
use super::sequencer_cond::Terms;
use super::stats::Stats;
use super::{ChannelAttempt, Dispatched, attempt, classify};

/// Полосы каналов одной отправки.
#[derive(Debug, Default, Clone)]
pub struct Lanes {
    /// Приняли (в том числе поздно).
    pub accepted: Vec<String>,
    /// Ответ неясен (таймаут, обрыв) — транзакция могла дойти.
    pub uncertain: Vec<String>,
    /// Ответа ещё нет.
    pub pending: Vec<String>,
}

/// Общая ручка полос.
pub type Accepted = Arc<Mutex<Lanes>>;

/// Снимок полос сейчас. Ошибок нет.
pub fn snapshot(a: &Accepted) -> Lanes {
    a.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Отправка с возвратом после первого «принят». Принимает: как dispatch (условие пулов — нет; время головы — да).
/// Возвращает: Dispatched с ручкой полос. Ошибки: как classify — все каналы отказали и узел транзакцию не знает.
pub(super) async fn run(
    ctx: &Ctx,
    stats: &Stats,
    ready: &[Ready],
    tx: &Bytes,
    tip_tx: Option<&Bytes>,
    max_block: u64,
    head_time: Option<u64>,
) -> GatewayResult<Dispatched> {
    let per = ready
        .iter()
        .map(|r| {
            let mut txs = vec![tx.clone()];
            if let (SendMethod::Bundle, Some(t)) = (r.method, tip_tx) {
                txs.push(t.clone());
            }
            txs
        })
        .collect();
    let mut all = vec![tx.clone()];
    all.extend(tip_tx.cloned());
    lanes(ctx, stats, ready, per, all, max_block, head_time).await
}

/// Аудит 3B B1: весь бандл из нескольких транзакций (dispatch_slice — граф и цикл DEX ↔ DEX) тем же правилом К-4 —
/// возврат после первого «принят». Принимает: окружение, счётчики, каналы, транзакции бандла, предел блока.
/// Возвращает и ошибки — как run.
pub(super) async fn slice(
    ctx: &Ctx,
    stats: &Stats,
    ready: &[Ready],
    txs: &[Bytes],
    max_block: u64,
) -> GatewayResult<Dispatched> {
    let per = ready.iter().map(|_| txs.to_vec()).collect();
    lanes(ctx, stats, ready, per, txs.to_vec(), max_block, None).await
}

/// Полосы каналов: per — транзакции каждого канала (по порядку ready), all — все отправленные (для classify).
/// Возвращает и ошибки — как run.
async fn lanes(
    ctx: &Ctx,
    stats: &Stats,
    ready: &[Ready],
    per: Vec<Vec<Bytes>>,
    all: Vec<Bytes>,
    max_block: u64,
    head_time: Option<u64>,
) -> GatewayResult<Dispatched> {
    let (out_tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ChannelAttempt>();
    for (r, txs) in ready.iter().zip(per) {
        let (ctx, r, out_tx) = (ctx.clone(), r.clone(), out_tx.clone());
        // Решение 502: класс срочности родителя (Trade на пути сделки) — в задачу (task_local не наследуется).
        tokio::spawn(crate::gateway::urgency::inherit(async move {
            let terms = Terms {
                head_time,
                known: None,
            };
            let a = attempt(&ctx, &r, &txs, max_block, terms, false).await;
            let _ = out_tx.send(a);
        }));
    }
    drop(out_tx);
    let mut got = Vec::new();
    let mut first_ok = false;
    while let Some(a) = rx.recv().await {
        first_ok = a.result.is_ok();
        got.push(a);
        if first_ok {
            break;
        }
    }
    if !first_ok {
        return classify(ctx, stats, got, &all, max_block, true).await;
    }
    let pending: Vec<String> = ready
        .iter()
        .map(|r| r.ch.id.to_string())
        .filter(|id| !got.iter().any(|a| a.id == id.as_str()))
        .collect();
    let mut out = classify(ctx, stats, got, &all, max_block, false).await?;
    let lanes: Accepted = Arc::new(Mutex::new(Lanes {
        accepted: out.accepted.clone(),
        uncertain: out.uncertain.clone(),
        pending,
    }));
    out.lanes = Some(lanes.clone());
    let (ctx, stats) = (ctx.clone(), stats.clone());
    // Решение 502: класс срочности родителя (Trade на пути сделки) — в задачу (task_local не наследуется).
    tokio::spawn(crate::gateway::urgency::inherit(async move {
        while let Some(a) = rx.recv().await {
            let id = a.id.to_string();
            let late = a.result.is_ok();
            let d = classify(&ctx, &stats, vec![a], &all, max_block, false).await;
            {
                let mut l = lanes.lock().unwrap_or_else(|p| p.into_inner());
                l.pending.retain(|p| p != &id);
                if let Ok(d) = &d {
                    l.accepted.extend(d.accepted.iter().cloned());
                    l.uncertain.extend(d.uncertain.iter().cloned());
                }
            }
            if late {
                let text = format!(
                    "канал {id} принял транзакцию после возврата отправки (поздняя полоса)"
                );
                ctx.log(Level::Info, "send.channel_late", text, None).await;
            }
        }
    }));
    Ok(out)
}
