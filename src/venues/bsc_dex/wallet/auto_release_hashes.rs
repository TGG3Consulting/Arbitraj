//! Файл: venues/bsc_dex/wallet/auto_release_hashes.rs
//! Что делает: решение 496 (дополнение решения 408) — самоснятие остановленной очереди кошелька (wallet/auto_release.rs)
//! смотрит не один хеш удержанной транзакции, а все наши хеши её nonce: исходную и её отмены. Отмены берутся из строки
//! SQLite (wallet/queue_store.rs Cancels — записаны до отправки, привязаны к nonce и исходному хешу; строка прошлого
//! nonce не используется) и из журнала отмен трекера в памяти (после перезапуска его нет). Здесь: список хешей,
//! чистое решение по найденным квитанциям (decide) и проверка «nonce заняла наша же отмена» для ветки намерения
//! (preintent_recover Foreign). Вынесено из auto_release.rs — размер файла.
//! Кто вызывает: wallet/auto_release.rs.
//! От чего зависит: wallet/queue_store.rs, send/track_util.rs (CancelLog), send/tip_variants (отмены манифеста владельца
//! nonce), node/rpc.rs, ctx.rs.
//! Настройки: нет.
//!
//! eth_getTransactionReceipt (transactionHash, from, blockNumber; null — транзакции нет в блоке) — execution-apis
//! 16caee27 src/eth/transaction.yaml, схема src/schemas/receipt.yaml.

use alloy_primitives::{Address, B256, U64};
use serde::Deserialize;
use serde_json::json;

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::super::send::tip_variants;
use super::super::send::track_util::{CancelLog, cancels_of};
use super::queue_store::{self, Cancels};

/// Нужные поля квитанции.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Mined {
    pub transaction_hash: B256,
    pub from: Address,
    pub block_number: U64,
}

/// Решение по найденным квитанциям наших хешей.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    /// Квитанция нашего хеша с нашими полями: (хеш, блок) — очередь снимается.
    Ours(B256, u64),
    /// Квитанция по нашему хешу с чужими полями (индекс в списке найденных) — снимает человек.
    Foreign(usize),
    /// Ни одной квитанции — ждать дальше.
    Absent,
}

/// Что делает: решение по квитанциям. Принимает: адрес кошелька, найденные квитанции (хеш запроса, поля). Возвращает:
/// первая квитанция с transactionHash = хеш запроса и from = кошелёк — Ours; иначе первая с чужими полями — Foreign;
/// пусто — Absent. Ошибок нет.
pub(super) fn decide(from: Address, found: &[(B256, Mined)]) -> Decision {
    let ours = |(h, m): &(B256, Mined)| m.transaction_hash == *h && m.from == from;
    if let Some((h, m)) = found.iter().find(|x| ours(x)) {
        return Decision::Ours(*h, m.block_number.to());
    }
    match found.iter().position(|x| !ours(x)) {
        Some(i) => Decision::Foreign(i),
        None => Decision::Absent,
    }
}

/// Что делает: все наши хеши nonce — исходная, отмены из строки SQLite этого nonce и хеша, отмены из памяти трекера
/// (без повторов, исходная первой). Принимает: окружение кошелька, nonce и хеш удержанной транзакции, журнал отмен в
/// памяти (None — после перезапуска). Ошибок нет: строка не прочитана — только то, что есть.
pub(super) async fn hashes(
    ctx: &Ctx,
    nonce: u64,
    hash: B256,
    mem: Option<&CancelLog>,
) -> Vec<B256> {
    let row = queue_store::cancels_load(ctx).await.ok().flatten();
    merged(
        hash,
        // Решение 497 (Q1): все наши хеши nonce (prior, исходная, замещения, отмены).
        Cancels::ours(row.as_ref(), nonce),
        mem.map(cancels_of).unwrap_or_default(),
    )
}

/// Исходная и отмены одним списком без повторов. Ошибок нет.
pub(super) fn merged(hash: B256, row: Vec<B256>, mem: Vec<B256>) -> Vec<B256> {
    let mut out = vec![hash];
    for h in row.into_iter().chain(mem) {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// Что делает: nonce заняла транзакция `taken`, не совпавшая с намерением (preintent_recover Foreign), — проверяет, не
/// наша ли это отмена: её хеш есть среди отмен этого nonce (строка SQLite, память трекера или отмены манифеста
/// владельца nonce) и квитанция по нему наша. Принимает: окружение, кошелёк, nonce и хеш удержанной транзакции, журнал
/// отмен в памяти, хеш занявшей. Возвращает: блок отмены или None (не наша отмена, квитанция не наша или не прочитана).
pub(super) async fn cancel_block(
    ctx: &Ctx,
    from: Address,
    (nonce, hash): (u64, B256),
    mem: Option<&CancelLog>,
    taken: B256,
) -> Option<u64> {
    let mut known = hashes(ctx, nonce, hash, mem).await;
    if let Ok(Some(root)) = tip_variants::owner_root(ctx, from, nonce).await
        && let Ok(Some(m)) = tip_variants::load(ctx, root).await
        && let Ok(list) = tip_variants::cancels(ctx, &m).await
    {
        known.extend(list);
    }
    if taken == hash || !known.contains(&taken) {
        return None;
    }
    let r = rpc::call::<Option<Mined>>(ctx, "eth_getTransactionReceipt", json!([taken])).await;
    match r {
        Ok(Some(m)) if m.transaction_hash == taken && m.from == from => Some(m.block_number.to()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "auto_release_hashes_tests.rs"]
mod tests;
