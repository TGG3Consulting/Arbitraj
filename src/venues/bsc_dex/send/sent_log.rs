//! Файл: venues/bsc_dex/send/sent_log.rs
//! Что делает: решение 496 — записи журнала с данными (JSON в поле data) о жизни транзакции кошелька, чтобы время и
//! блок отправки, цена газа и то, чей хеш занял nonce, читались запросом к журналу (до релиза у записей send.* поле
//! data было пустым):
//! - send.sent (информация) — транзакция или бандл ушли в каналы: хеш, nonce, адрес, первые 4 байта данных (по ним
//!   видно разрешение 0x095ea7b3 и перевод 0xa9059cbb), цена газа, блок отправки, предел блока, каналы, время ответа
//!   каждого канала, хеши вариантов;
//! - send.final (информация) — nonce занят, очередь свободна: исход, какой хеш занял nonce, блок, блоков от отправки,
//!   сколько отмен отправлено, цена и газ вошедшей отмены.
//!
//! Запись журнала уходит в очередь и не ждётся (storage/journal.rs) — отправку и очередь кошелька не задерживает.
//! Кто вызывает: exec/txs.rs, exec/bundle_send.rs (sent, sent_bundle), send/settle.rs (done).
//! От чего зависит: send/track_util.rs (Tracked, Follow), send/receipt.rs, ctx.rs, storage/journal.rs.
//! Настройки: нет.

use alloy_primitives::{B256, Bytes, TxKind, U256};
use serde_json::{Value, json};

use crate::core::types::TxOutcome;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::Dispatched;
use super::track_util::{Follow, Tracked, cancels_of};

/// Что отправлено (одиночная транзакция).
pub struct Sent<'a> {
    pub hash: B256,
    pub nonce: u64,
    pub to: TxKind,
    pub data: &'a Bytes,
    /// Потолок цены за единицу газа, wei (legacy — gasPrice; тип 2 — maxFeePerGas).
    pub price_wei: U256,
    pub sent_block: u64,
    pub max_block: u64,
    pub variants: Vec<B256>,
}

/// Время ответа каналов: {канал: мс}. Ошибок нет.
fn channels_ms(d: &Dispatched) -> Value {
    Value::Object(
        d.ms.iter()
            .map(|(id, ms)| (id.clone(), json!(ms)))
            .collect(),
    )
}

/// Первые 4 байта данных вызова («0x…»); данных меньше — как есть. Ошибок нет.
fn selector(data: &Bytes) -> String {
    format!("0x{}", hex::encode(&data[..data.len().min(4)]))
}

/// Что делает: запись send.sent одиночной транзакции. Принимает: окружение, что отправлено, итог отправки по каналам.
/// Ошибок нет.
pub async fn sent(ctx: &Ctx, s: Sent<'_>, d: &Dispatched) {
    let to = match s.to {
        TxKind::Call(a) => json!(a),
        TxKind::Create => Value::Null,
    };
    let data = json!({
        "hash": s.hash, "nonce": s.nonce, "to": to, "selector": selector(s.data),
        "price_wei": s.price_wei.to_string(), "sent_block": s.sent_block, "max_block": s.max_block,
        "channels": d.all(), "channels_ms": channels_ms(d), "variants": s.variants,
    });
    let msg = format!(
        "{} отправлена: nonce {}, {} wei, блок {}, каналы: {}",
        s.hash,
        s.nonce,
        s.price_wei,
        s.sent_block,
        d.all().join(", ")
    );
    ctx.log(Level::Info, "send.sent", msg, Some(data)).await;
}

/// Что делает: запись send.sent бандла. Принимает: окружение, хеши транзакций бандла по порядку, первый nonce, цену
/// газа (wei), блок отправки, предел блока, итог отправки по каналам. Ошибок нет.
pub async fn sent_bundle(
    ctx: &Ctx,
    hashes: &[B256],
    first_nonce: u64,
    price_wei: U256,
    (sent_block, max_block): (u64, u64),
    d: &Dispatched,
) {
    let data = json!({
        "hashes": hashes, "first_nonce": first_nonce, "price_wei": price_wei.to_string(),
        "sent_block": sent_block, "max_block": max_block, "channels": d.all(), "channels_ms": channels_ms(d),
    });
    let msg = format!(
        "Бандл из {} транзакций отправлен: первый nonce {first_nonce}, {price_wei} wei, блок {sent_block}, каналы: {}",
        hashes.len(),
        d.all().join(", ")
    );
    ctx.log(Level::Info, "send.sent", msg, Some(data)).await;
}

/// Что делает: запись send.final — nonce занят (или «выброшена» без отмены), очередь свободна. Принимает: окружение,
/// хеш и nonce транзакции, итог слежения, данные трекера (None — бандл или восстановление: без блока отправки и числа
/// отмен). Ошибок нет.
pub async fn done(ctx: &Ctx, hash: B256, nonce: u64, t: &Tracked, f: Option<&Follow>) {
    let outcome = match t.outcome {
        TxOutcome::Included => "Included",
        TxOutcome::Reverted => "Reverted",
        TxOutcome::NotIncluded => "NotIncluded",
        TxOutcome::Replaced => "Replaced",
        TxOutcome::Pending => "Pending",
    };
    // Чей хеш занял nonce: отмена (с её квитанцией) или сама транзакция / её вариант (хеш — из квитанции).
    let (by, receipt) = match (&t.cancel, &t.receipt) {
        (Some((h, r)), _) => (Some(*h), Some(r)),
        (None, Some(r)) => (r.transaction_hash.or(Some(hash)), Some(r)),
        (None, None) => (None, None),
    };
    let block = receipt.map(|r| r.block_number.to::<u64>());
    let from_sent = match (block, f) {
        (Some(b), Some(f)) => Some(b.saturating_sub(f.sent_block)),
        _ => None,
    };
    let cancel = t.cancel.as_ref().map(|(_, r)| r);
    let data = json!({
        "hash": hash, "nonce": nonce, "outcome": outcome, "by": by, "block": block,
        "blocks_from_sent": from_sent, "cancels": f.map(|f| cancels_of(&f.cancels).len()),
        "cancel_price_wei": cancel.map(|r| r.effective_gas_price.to_string()),
        "cancel_gas_bnb": cancel.and_then(|r| r.gas_bnb()).map(|g| g.to_string()),
    });
    let msg = match (by, block) {
        (Some(by), Some(b)) => {
            format!("{hash}: nonce {nonce} занят в блоке {b} транзакцией {by} — {outcome}")
        }
        _ => format!("{hash}: nonce {nonce} — {outcome}"),
    };
    ctx.log(Level::Info, "send.final", msg, Some(data)).await;
}
