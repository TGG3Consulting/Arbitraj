//! Файл: storage/wallet_queue.rs
//! Что делает: состояние очереди транзакций кошелька DEX в SQLite (таблица wallet_queue: площадка → JSON
//! WalletQueueState) — чтобы «остановлена до ручной проверки» (и «ждёт итога» во время перезапуска) пережила перезапуск.
//! Решение 496: хеши отмен транзакции, которой занята очередь, — отдельная строка таблицы core_state того же файла
//! (вид wallet_queue_cancels, id — ключ очереди кошелька): пишется ДО отправки отмены, чтобы самоснятие и перезапуск
//! видели все наши хеши nonce. Таблица wallet_queue и её формат не меняются (прежняя сборка эту строку не читает).
//! Кто вызывает: venues/bsc_dex/wallet/queue_store.rs.
//! Решение 353: таблица — в файле учёта ядра ledger.sqlite (storage/ledger_db.rs): запись «ждёт итога» перед отправкой
//! транзакции ждёт только свой коммит, а не очередь основной базы.
//! От чего зависит: storage/db.rs (ledger), storage/ledger_db.rs.
//! Настройки: нет.

use chrono::Utc;
use rusqlite::{OptionalExtension, params};

use super::db::{Db, DbError};

/// Сохранённое состояние площадки (JSON). None — не сохранялось. Ошибки: база.
pub async fn load(db: &Db, venue: &str) -> Result<Option<String>, DbError> {
    let v = venue.to_string();
    db.ledger()
        .read(move |c| {
            c.query_row(
                "SELECT body FROM wallet_queue WHERE venue = ?1",
                params![v],
                |r| r.get(0),
            )
            .optional()
        })
        .await
}

/// Сохраняет состояние площадки (JSON). Ошибки: база.
pub async fn save(db: &Db, venue: &str, body: String) -> Result<(), DbError> {
    let v = venue.to_string();
    let at = Utc::now().to_rfc3339();
    // Будущее записи — в куче (Box::pin): шаг отправки транзакции DEX не растёт на его размер.
    Box::pin(db.ledger().write(move |c| {
        c.execute(
            "INSERT INTO wallet_queue (venue, body, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(venue) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
            params![v, body, at],
        )
        .map(|_| ())
    }))
    .await
}

/// Вид строки core_state с хешами отмен (решение 496).
const CANCELS: &str = "wallet_queue_cancels";

/// Хеши отмен очереди (JSON строки вида wallet_queue_cancels). None — не сохранялось. Ошибки: база.
pub async fn cancels_load(db: &Db, key: &str) -> Result<Option<String>, DbError> {
    let k = key.to_string();
    db.ledger()
        .read(move |c| {
            c.query_row(
                "SELECT body FROM core_state WHERE kind = ?1 AND id = ?2",
                params![CANCELS, k],
                |r| r.get(0),
            )
            .optional()
        })
        .await
}

/// Что делает: меняет строку хешей отмен одной транзакцией SQLite (чтение → новое тело → запись) и ждёт коммита.
/// Принимает: ключ очереди, функцию «прежнее тело (None — строки нет) → новое тело». Ошибки: база.
pub async fn cancels_update(
    db: &Db,
    key: &str,
    next: impl FnOnce(Option<String>) -> String + Send + 'static,
) -> Result<(), DbError> {
    let k = key.to_string();
    let at = Utc::now().to_rfc3339();
    Box::pin(db.ledger().write(move |c| {
        let tx = c.transaction()?;
        let old: Option<String> = tx
            .query_row(
                "SELECT body FROM core_state WHERE kind = ?1 AND id = ?2",
                params![CANCELS, k],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO core_state (kind, id, body, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(kind, id) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
            params![CANCELS, k, next(old), at],
        )?;
        tx.commit()
    }))
    .await
}
