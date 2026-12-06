//! Файл: venues/bsc_dex/exec/chain_tx.rs
//! Что делает: факт транзакции для ядра (ChainTx) из итога слежения: хеш, nonce, каналы, способ, исход, блок, газ
//! своей квитанции, чаевые (только если транзакция в блоке), отмена, занявшая nonce, — отдельно.
//! Решение 236, дополнение п. 6 (техлид 09.11 по поручению Тиграна): чаевые канала — ОТДЕЛЬНАЯ транзакция перевода
//! BNB (nonce + 1 в том же бандле, exec/txs.rs); её газ — по её квитанции (tip_gas), в ChainTx.tip_gas_bnb.
//! Кто вызывает: exec/txs.rs (chain_tx, tip_gas), exec/single_rebuild.rs, exec/swap_rebuild.rs (chain_tx),
//! resolve.rs (tip_gas — позднее выяснение).
//! От чего зависит: core/types (ChainTx), send/track.rs (Tracked), send/receipt.rs, ctx.rs (журнал).
//! Настройки: нет.
//!
//! Квитанция (gasUsed, effectiveGasPrice) — execution-apis 16caee27 src/eth/transaction.yaml#L127-L165.

use alloy_primitives::B256;
use rust_decimal::Decimal;

use crate::core::types::{ChainTx, SendMethod};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::send::receipt::Receipt;
use super::super::send::track::Tracked;

/// ChainTx из итога. Газ — только самой транзакции (её квитанция); отмена, занявшая nonce, — отдельно
/// (cancel_hash, cancel_gas_bnb). Ошибок нет.
pub fn chain_tx(
    hash: B256,
    nonce: u64,
    channels: Vec<String>,
    method: SendMethod,
    t: &Tracked,
    _signed_tip: Option<Decimal>,
) -> ChainTx {
    let own = t.receipt.as_ref();
    ChainTx {
        hash,
        nonce,
        channels,
        method,
        outcome: t.outcome,
        block: own.map(|r| r.block_number.to()),
        gas_used: own.map(|r| r.gas_used.to()),
        gas_bnb: own.and_then(|r| r.gas_bnb()),
        tip_bnb: None,
        cancel_hash: t.cancel.as_ref().map(|c| c.0),
        cancel_gas_bnb: t.cancel.as_ref().and_then(|c| c.1.gas_bnb()),
        approve_gas_bnb: None,
        tip_hash: None,
        tip_gas_bnb: None,
    }
}

/// Receipt for the signed payment is the monetary fact. A swap receipt or a
/// builder acknowledgement cannot establish whether this separate transfer was paid.
pub fn set_tip_receipt(
    chain: &mut ChainTx,
    signed: Decimal,
    receipt: Option<&Receipt>,
) -> Option<String> {
    chain.tip_bnb = None;
    chain.tip_gas_bnb = None;
    let hash = chain.tip_hash?;
    let Some(r) = receipt else {
        return Some(format!(
            "газ перевода чаевых tx {hash} не прочитан: квитанции нет; в итог сделки не вошёл"
        ));
    };
    if r.transaction_hash != Some(hash) || r.status > alloy_primitives::U64::from(1u8) {
        return Some(format!(
            "квитанция перевода чаевых tx {hash}: другой хеш или неизвестный статус"
        ));
    }
    if r.status == alloy_primitives::U64::from(1u8) {
        chain.tip_bnb = Some(signed);
    }
    chain.tip_gas_bnb = r.gas_bnb();
    chain
        .tip_gas_bnb
        .is_none()
        .then(|| format!("газ перевода чаевых tx {hash} не переводится в Decimal"))
}

pub async fn tip_gas(ctx: &Ctx, mut chain: ChainTx, signed: Option<Decimal>) -> ChainTx {
    let (Some(amount), Some(h)) = (signed, chain.tip_hash) else {
        return chain;
    };
    let why = match super::super::send::receipt::read(ctx, h).await {
        Ok(Some(r)) => match super::super::send::canonical_receipt::verify(ctx, h, &r).await {
            Ok(()) => set_tip_receipt(&mut chain, amount, Some(&r)),
            Err(e) => Some(format!(
                "fixed tip {h} awaits canonical receipt: {}",
                e.message
            )),
        },
        Ok(None) => set_tip_receipt(&mut chain, amount, None),
        Err(e) => Some(format!(
            "квитанция перевода чаевых {h} к свопу {}: {}",
            chain.hash, e.message
        )),
    };
    if let Some(why) = why {
        ctx.log(Level::Warn, "send.tip_gas", why, None).await;
    }
    chain
}
