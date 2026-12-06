//! Файл: venues/bsc_dex/send/stall_emit.rs
//! Что делает: решение 497 (E1, spec-Q §3.2) — события застревания очереди кошелька из трекера «быстрой платной
//! отмены» (send/track_step.rs): первая платная попытка — сразу событие WalletQueue{Busy, overdue, stall} (открытие
//! застревания: последняя поданная — исходная); каждая новая подписанная попытка (замещение или отмена) — событие с
//! обновлённым stall. Шлётся, только пока очередь занята этой транзакцией (как overdue, аудит F-5 К8); флаг overdue
//! сохраняется (ворота новых входов ядра, core/market_state.rs). Повтор подачи (Resend) события не шлёт.
//! Кто вызывает: send/track_step.rs.
//! От чего зависит: wallet/queue_stall.rs, send/track_util.rs (Watch), send/stats.rs.
//! Настройки: нет.

use alloy_primitives::{B256, U256};

use crate::core::types::{AttemptKind, DexAccountId, Stall, WalletQueue, WalletQueueState};
use crate::gateway::events::MarketEvent;

use super::super::wallet::queue_stall::{self, Origin};
use super::track_util::Watch;

/// Что делает: открывает застревание и шлёт событие (первая платная попытка). Принимает: что отслеживается, голову
/// узла. Ошибок нет.
pub fn open(w: &Watch, head: u64) {
    let aliases = w
        .variants
        .as_ref()
        .map(|m| m.variants.iter().map(|v| v.hash).collect())
        .unwrap_or_default();
    let o = Origin {
        since: w.sent_at,
        nonce: w.nonce,
        op: &w.op,
        hash: w.hash,
        price_wei: w.price.cap(),
        aliases,
    };
    let stall = queue_stall::open(w.queue.stall(), o, head);
    emit(w, stall);
}

/// Что делает: новая подписанная попытка — событие с обновлённым stall. Принимает: что отслеживается, хеш попытки, вид,
/// цену газа (wei), голову. Ошибок нет.
pub fn attempt(w: &Watch, hash: B256, kind: AttemptKind, price: U256, head: u64) {
    if let Some(stall) = queue_stall::push(w.queue.stall(), hash, kind, price, head) {
        emit(w, stall);
    }
}

/// Событие Busy{этой транзакции} с overdue и stall; очередь занята другим — не шлётся. Ошибок нет.
fn emit(w: &Watch, stall: Stall) {
    let state = w.queue.state();
    if !matches!(&state, WalletQueueState::Busy { hash, .. } if *hash == w.hash) {
        return;
    }
    w.stats.emit(MarketEvent::WalletQueue(WalletQueue {
        venue: w.ctx.venue(),
        account: w.ctx.account.clone().map(DexAccountId),
        state,
        nonce_taken: None,
        note: None,
        overdue: true,
        stall: Some(Box::new(stall)),
        resolved: None,
    }));
}
