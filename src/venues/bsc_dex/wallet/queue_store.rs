//! Файл: venues/bsc_dex/wallet/queue_store.rs
//! Что делает: хранение состояния очереди кошелька в SQLite (storage/wallet_queue.rs), чтобы оно пережило перезапуск:
//! «остановлена до ручной проверки» остаётся остановленной до кнопки «Снять очередь после ручной проверки»; «ждёт
//! итога» при запуске значит, что процесс прервался во время ожидания — исход транзакции неизвестен, очередь
//! становится «остановлена до ручной проверки» (решение 46: прерванное перезапуском само не продолжается).
//! Решение 132: строка — своя у каждого кошелька (ключ очереди записи кошелька; у кошелька переноса — прежняя «bsc_dex»).
//! Решение 496: хеши отмен транзакции, которой занята очередь (Cancels: nonce, исходный хеш, отмены), — отдельной
//! строкой (storage/wallet_queue.rs cancels_*), ДО отправки отмены: самоснятие (wallet/auto_release.rs) и перезапуск
//! видят все наши хеши nonce. Строка привязана к nonce и исходному хешу — строка прошлого nonce не используется.
//! Решение 497 (W1): запись — в wallet_state.sqlite своим писателем без ожидания коммита (storage/wallet_queue.rs,
//! storage/wallet_db.rs); итог записи — wallet/persist.rs.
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

/// Сохраняет состояние без ожидания коммита (решение 497, W1): запись ставится писателю wallet_state.sqlite, итог —
/// wallet/persist.rs (журнал, счёт ошибок подряд). Ошибок нет.
pub async fn save(ctx: &Ctx, state: &WalletQueueState) {
    if let Err(e) = save_checked(ctx, state).await {
        let msg = format!("Состояние очереди кошелька не сохранено: {e}");
        ctx.log(Level::Error, "send.queue_store", msg, None).await;
    }
}

/// Решение 497 (W1, места №5, №9 spec-Q-v12 §2.18): состояние уже в памяти Nonces, запись — без ожидания коммита.
/// Ошибки: Err(причина) — состояние не сериализовано или кошелёк не определён (запись не поставлена).
pub async fn save_checked(ctx: &Ctx, state: &WalletQueueState) -> Result<(), String> {
    let w = ctx.wallet().map_err(|e| e.message)?;
    let body = serde_json::to_string(state).map_err(|e| e.to_string())?;
    let done = super::persist::done(ctx, &w.queue_key);
    wallet_queue::save(ctx.journal.db(), &w.queue_key, body, done);
    Ok(())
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
                "перезапуск во время ожидания итога транзакции {hash} (nonce {nonce}) — исход неизвестен, выясняется после перезапуска"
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
    /// Решение 497 (Q1): хеши прежних операций того же nonce и их отмен (после ручного снятия следующая операция
    /// берёт тот же nonce) — квитанция любого из них для новой операции = «nonce занят нашей транзакцией».
    #[serde(default)]
    pub prior: Vec<B256>,
    /// Решение 497 (R1): хеши замещений исходной (тот же nonce).
    #[serde(default)]
    pub subs: Vec<B256>,
    /// Решение 497 (Q2): RLP последней подписанной попытки (отмены) — подача после перезапуска. Подписанная
    /// транзакция публична (уходит в каналы), ключ не хранится.
    #[serde(default)]
    pub raw: Option<alloy_primitives::Bytes>,
    /// Решение 497 (W2): блок отправки исходной (Watch.sent_block) — нижняя граница поиска транзакции на nonce по
    /// телам блоков (wallet/nonce_find.rs), когда узел не отдаёт старое состояние. None — строка до этого поля.
    #[serde(default)]
    pub first_block: Option<u64>,
    /// Решение 497 (S1): id сделки, запрос сделки (TradeRequest JSON) и «чем найти» (PendingRef JSON) исходной — для
    /// выяснения исхода после перезапуска (Venue::pending_for). None — не своп или строка до этих полей.
    #[serde(default)]
    pub deal: Option<String>,
    #[serde(default)]
    pub req: Option<String>,
    #[serde(default)]
    pub pend: Option<String>,
}

impl Cancels {
    /// Что делает: строка с добавленной отменой. Принимает: прежнюю строку (None — нет), nonce и хеш исходной, хеш
    /// отмены. Возвращает: строка этого nonce и хеша — отмена дописана (без повтора); иначе новая строка. Ошибок нет.
    /// Решение 497 (Q1): строка того же nonce с другой исходной — прежние исходная, замещения и отмены переносятся в
    /// prior, строка продолжается для новой; строка другого nonce — заменяется. Q2: raw — последняя подписанная отмена.
    pub fn with(
        old: Option<Self>,
        nonce: u64,
        hash: B256,
        cancel: B256,
        raw: Option<alloy_primitives::Bytes>,
    ) -> Self {
        let mut row = Self::restart(old, nonce, hash);
        if !row.cancels.contains(&cancel) {
            row.cancels.push(cancel);
        }
        if raw.is_some() {
            row.raw = raw;
        }
        row
    }

    /// Пустая строка (поля по умолчанию). Ошибок нет.
    fn empty() -> Self {
        Self {
            nonce: 0,
            hash: B256::ZERO,
            cancels: vec![],
            prior: vec![],
            subs: vec![],
            raw: None,
            first_block: None,
            deal: None,
            req: None,
            pend: None,
        }
    }

    /// Решение 497 (Q1): строка для операции (nonce, hash): та же — как есть; тот же nonce, другая исходная — прежние
    /// исходная, замещения и отмены в prior; другой nonce или строки нет — новая. Ошибок нет.
    pub fn restart(old: Option<Self>, nonce: u64, hash: B256) -> Self {
        match old {
            Some(r) if r.nonce == nonce && r.hash == hash => r,
            Some(r) if r.nonce == nonce => {
                let mut prior = r.prior;
                for h in std::iter::once(r.hash).chain(r.subs).chain(r.cancels) {
                    if !prior.contains(&h) {
                        prior.push(h);
                    }
                }
                Self {
                    nonce,
                    hash,
                    prior,
                    ..Self::empty()
                }
            }
            _ => Self {
                nonce,
                hash,
                ..Self::empty()
            },
        }
    }

    /// Решение 497 (Q1): все наши хеши nonce — prior, исходная, замещения, отмены (строка другого nonce — пусто).
    /// Ошибок нет.
    pub fn ours(row: Option<&Self>, nonce: u64) -> Vec<B256> {
        let Some(r) = row.filter(|r| r.nonce == nonce) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for h in r
            .prior
            .iter()
            .chain([&r.hash])
            .chain(&r.subs)
            .chain(&r.cancels)
        {
            if !out.contains(h) {
                out.push(*h);
            }
        }
        out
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
    cancels_add_at(ctx, &key, (nonce, hash, None), cancel, None).await
}

/// cancels_add с ключом очереди, прочитанным заранее (решение 398). Решение 497 (W1, место №1): хеш уже в памяти
/// трекера, запись ставится писателю без ожидания коммита — отмена уходит сразу. Принимает: окружение (только база),
/// ключ очереди кошелька, nonce и хеш исходной, хеш отмены. Ошибок нет (итог записи — wallet/persist.rs); Result
/// оставлен для вызывающих.
pub async fn cancels_add_at(
    ctx: &Ctx,
    key: &str,
    (nonce, hash, sent): (u64, B256, Option<u64>),
    cancel: B256,
    raw: Option<alloy_primitives::Bytes>,
) -> Result<(), String> {
    let done = super::persist::done(ctx, key);
    wallet_queue::cancels_update(
        ctx.journal.db(),
        key,
        move |old| {
            let old = old.and_then(|b| serde_json::from_str::<Cancels>(&b).ok());
            let mut row = Cancels::with(old, nonce, hash, cancel, raw);
            if row.first_block.is_none() {
                row.first_block = sent;
            }
            // Строка из чисел и хешей сериализуется всегда; пустая строка читается как «нет строки».
            serde_json::to_string(&row).unwrap_or_default()
        },
        done,
    );
    Ok(())
}

/// Решение 497 (R1): записывает хеш и RLP замещения ДО его подачи (писатель без ожидания коммита). Принимает:
/// окружение, ключ очереди, nonce и хеш исходной, хеш замещения, RLP. Ошибок не возвращает: итог записи (и ошибка)
/// идёт в wallet/persist.rs done → событие WalletPersist (ворота и тревога, core/wallet_persist.rs, Р16) — аудит М1.
pub fn subs_add_at(
    ctx: &Ctx,
    key: &str,
    (nonce, hash, sent): (u64, B256, u64),
    sub: B256,
    raw: alloy_primitives::Bytes,
) {
    let done = super::persist::done(ctx, key);
    wallet_queue::cancels_update(
        ctx.journal.db(),
        key,
        move |old| {
            let old = old.and_then(|b| serde_json::from_str::<Cancels>(&b).ok());
            let mut row = Cancels::restart(old, nonce, hash);
            if !row.subs.contains(&sub) {
                row.subs.push(sub);
            }
            row.raw = Some(raw);
            row.first_block.get_or_insert(sent);
            serde_json::to_string(&row).unwrap_or_default()
        },
        done,
    );
}

/// Что делает: решение 497 (S1) — строка попыток исходной транзакции до её отправки: блок отправки, сделка, запрос и
/// «чем найти» (exec/restart_row.rs). Писатель кошелька без ожидания коммита. Принимает: окружение, ключ очереди,
/// (nonce, хеш, блок), (сделка, запрос JSON, «чем найти» JSON). Ошибок нет (итог записи — wallet/persist.rs).
pub fn intent_at(
    ctx: &Ctx,
    key: &str,
    (nonce, hash, block): (u64, B256, u64),
    (deal, req, pend): (Option<String>, Option<String>, Option<String>),
) {
    let done = super::persist::done(ctx, key);
    wallet_queue::cancels_update(
        ctx.journal.db(),
        key,
        move |old| {
            let old = old.and_then(|b| serde_json::from_str::<Cancels>(&b).ok());
            let mut row = Cancels::restart(old, nonce, hash);
            row.first_block.get_or_insert(block);
            if deal.is_some() {
                (row.deal, row.req, row.pend) = (deal, req, pend);
            }
            serde_json::to_string(&row).unwrap_or_default()
        },
        done,
    );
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
