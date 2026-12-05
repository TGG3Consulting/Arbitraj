//! Файл: venues/bsc_dex/wallet/queue_store.rs
//! Что делает: хранение состояния очереди кошелька в SQLite (storage/wallet_queue.rs), чтобы оно пережило перезапуск:
//! «остановлена до ручной проверки» остаётся остановленной до кнопки «Снять очередь после ручной проверки»; «ждёт
//! итога» при запуске значит, что процесс прервался во время ожидания — исход транзакции неизвестен, очередь
//! становится «остановлена до ручной проверки» (решение 46: прерванное перезапуском само не продолжается).
//! Решение 132: строка — своя у каждого кошелька (ключ очереди записи кошелька; у кошелька переноса — прежняя «bsc_dex»).
//! Решение 496: хеши отмен транзакции, которой занята очередь (Cancels: nonce, исходный хеш, отмены), — отдельной
//! строкой (storage/wallet_queue.rs cancels_*), ДО отправки отмены: самоснятие (wallet/auto_release.rs) и перезапуск
//! видят все наши хеши nonce. Строка привязана к nonce и исходному хешу — строка прошлого nonce не используется.
//! Кто вызывает: wallet/nonce.rs (restore), send/settle.rs, wallet/deposit.rs (save), send/cancel.rs (cancels_add),
//! wallet/auto_release_hashes.rs (cancels_load).
//! От чего зависит: storage/wallet_queue.rs, ctx.rs (журнал и его база).
//! Настройки: нет.

use alloy_primitives::B256;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::core::types::WalletQueueState;
use crate::storage::journal::Level;
use crate::storage::wallet_queue;

use super::super::ctx::Ctx;

/// Сохраняет состояние. Сбой базы — в журнал (ошибка): после перезапуска состояние может быть старым. Ошибок нет.
pub async fn save(ctx: &Ctx, state: &WalletQueueState) {
    let res = save_checked(ctx, state).await;
    if let Err(e) = res {
        let msg = format!("Состояние очереди кошелька не сохранено в SQLite: {e}");
        ctx.log(Level::Error, "send.queue_store", msg, None).await;
    }
}

/// Запись с подтверждением SQLite перед публикацией денежной операции.
pub async fn save_checked(ctx: &Ctx, state: &WalletQueueState) -> Result<(), String> {
    match (serde_json::to_string(state), ctx.wallet()) {
        (Ok(body), Ok(w)) => wallet_queue::save(ctx.journal.db(), &w.queue_key, body)
            .await
            .map_err(|e| e.to_string()),
        (Err(e), _) => Err(e.to_string()),
        (_, Err(e)) => Err(e.message),
    }
}

/// Состояние после перезапуска. None — не сохранялось. «Ждёт итога» → «остановлена до ручной проверки».
/// Ошибки: Err(причина) — база не прочитана или запись не разобрана (вызывающий останавливает очередь).
pub async fn load(ctx: &Ctx) -> Result<Option<WalletQueueState>, String> {
    let key = ctx.wallet().map_err(|e| e.message)?.queue_key;
    let body = wallet_queue::load(ctx.journal.db(), &key)
        .await
        .map_err(|e| e.to_string())?;
    let Some(body) = body else { return Ok(None) };
    let st: WalletQueueState = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    Ok(Some(match st {
        WalletQueueState::Busy { nonce, hash, .. } => WalletQueueState::Halted {
            reason: format!(
                "перезапуск во время ожидания итога транзакции {hash} (nonce {nonce}) — исход неизвестен"
            ),
            nonce: Some(nonce),
            hash: Some(hash),
            since: Utc::now(),
        },
        other => other,
    }))
}

/// Хеши отмен транзакции, которой занята очередь кошелька (решение 496).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cancels {
    /// Nonce исходной транзакции (и всех её отмен).
    pub nonce: u64,
    /// Хеш исходной транзакции.
    pub hash: B256,
    /// Хеши отмен по порядку: записаны до отправки — отмена могла и не уйти (квитанции у такой не будет).
    pub cancels: Vec<B256>,
}

impl Cancels {
    /// Что делает: строка с добавленной отменой. Принимает: прежнюю строку (None — нет), nonce и хеш исходной, хеш
    /// отмены. Возвращает: строка этого nonce и хеша — отмена дописана (без повтора); иначе новая строка. Ошибок нет.
    pub fn with(old: Option<Self>, nonce: u64, hash: B256, cancel: B256) -> Self {
        let mut row = old
            .filter(|r| r.nonce == nonce && r.hash == hash)
            .unwrap_or(Self {
                nonce,
                hash,
                cancels: vec![],
            });
        if !row.cancels.contains(&cancel) {
            row.cancels.push(cancel);
        }
        row
    }

    /// Отмены этой транзакции: строка другого nonce или другого исходного хеша — пусто. Ошибок нет.
    pub fn of(row: Option<Self>, nonce: u64, hash: B256) -> Vec<B256> {
        row.filter(|r| r.nonce == nonce && r.hash == hash)
            .map(|r| r.cancels)
            .unwrap_or_default()
    }
}

/// Что делает: записывает хеш отмены ДО её отправки и ждёт коммита SQLite. Принимает: окружение кошелька, nonce и хеш
/// исходной транзакции, хеш отмены. Ошибки: Err(причина) — кошелёк не определён или база не записала (отмена тогда
/// не отправляется: трекер повторит на следующем сроке).
pub async fn cancels_add(ctx: &Ctx, nonce: u64, hash: B256, cancel: B256) -> Result<(), String> {
    let key = ctx.wallet().map_err(|e| e.message)?.queue_key;
    cancels_add_at(ctx, &key, nonce, hash, cancel).await
}

/// cancels_add с ключом очереди, прочитанным заранее (решение 398: отмена уходит после исходной транзакции и
/// настройки не читает — ключ берётся до отправки и лежит в Watch). Принимает: окружение (только база), ключ очереди
/// кошелька, nonce и хеш исходной, хеш отмены. Ошибки: Err(причина) — база не записала.
pub async fn cancels_add_at(
    ctx: &Ctx,
    key: &str,
    nonce: u64,
    hash: B256,
    cancel: B256,
) -> Result<(), String> {
    wallet_queue::cancels_update(ctx.journal.db(), key, move |old| {
        let old = old.and_then(|b| serde_json::from_str::<Cancels>(&b).ok());
        let row = Cancels::with(old, nonce, hash, cancel);
        // Строка из чисел и хешей сериализуется всегда; пустая строка читается как «нет строки».
        serde_json::to_string(&row).unwrap_or_default()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Строка хешей отмен кошелька. None — не сохранялась. Ошибки: Err(причина) — база не прочитана или строка не
/// разобрана.
pub async fn cancels_load(ctx: &Ctx) -> Result<Option<Cancels>, String> {
    let key = ctx.wallet().map_err(|e| e.message)?.queue_key;
    let body = wallet_queue::cancels_load(ctx.journal.db(), &key)
        .await
        .map_err(|e| e.to_string())?;
    body.map(|b| serde_json::from_str(&b).map_err(|e| e.to_string()))
        .transpose()
}
