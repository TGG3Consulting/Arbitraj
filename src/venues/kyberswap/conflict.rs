//! Файл: venues/kyberswap/conflict.rs
//! Что делает: решение 613 (п. 5) — узел не принял отправку свопа или перевода. «Nonce too low» — номер могла занять и эта же
//! транзакция (узел уже держал её), поэтому бот ждёт квитанцию по её хешу до обычного срока:
//! - квитанция есть — обычный итог (в блоке или откат);
//! - квитанции нет, а номер в сети уже занят — его заняла другая транзакция, эта не войдёт: отказ NonceConflict;
//! - номер свободен или узел не ответил — исход неизвестен с хешем.
//!
//! Прочие ошибки — как раньше, errors.rs lost. Настроек здесь не читает: сроки — от вызывающего (решение 398).
//! Кто вызывает: tx.rs (run у swap и transfer). От чего зависит: tx.rs (track, done, Wait), node.rs, errors.rs.

use alloy_primitives::{Address, B256};

use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::ctx::Ctx;
use super::tx::{Done, Wait, done, track};
use super::{errors, node};

/// Итог отправки, на которую узел ответил ошибкой. Принимает: ошибку, кошелёк, (хеш, nonce), сроки. Ошибки: см. шапку.
pub(super) async fn settle(
    ctx: &Ctx,
    e: GatewayError,
    from: Address,
    (hash, nonce): (B256, u64),
    wait: Wait,
) -> GatewayResult<Done> {
    let fact = done(hash, nonce, None).chain;
    if e.code != ErrorCode::NonceConflict {
        return Err(errors::lost(e, fact));
    }
    let d = track(ctx, hash, nonce, wait).await;
    if d.receipt.is_some() {
        return Ok(d);
    }
    if !matches!(node::tx_count(ctx, from).await, Ok(n) if n > nonce) {
        return Err(errors::lost(e, fact));
    }
    // Номер занят: квитанция могла появиться между последним опросом и этим ответом.
    match node::receipt(ctx, hash).await {
        Ok(Some(r)) => Ok(done(hash, nonce, Some(r))),
        Ok(None) => Err(e),
        Err(_) => Err(errors::lost(e, fact)),
    }
}
