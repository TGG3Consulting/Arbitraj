//! Файл: storage/wallet_queue.rs
//! Что делает: состояние очереди транзакций кошелька DEX в SQLite (таблица wallet_queue: ключ очереди → JSON
//! WalletQueueState) — чтобы «остановлена до ручной проверки» пережила перезапуск. Решение 496: хеши отмен
//! транзакции, которой занята очередь, — строка core_state вида wallet_queue_cancels.
//! Решение 497 (W1, spec-Q-v12 §2.18): обе строки — в отдельном файле wallet_state.sqlite своим писателем
//! (storage/wallet_db.rs) БЕЗ ожидания коммита: вызывающий ставит запись и идёт дальше, итог — в обратный вызов.
//! Запись с версией: версию назначает писатель в момент записи (прежняя + 1; аудит 3C C3). Зеркало для отката на
//! 238606c5 — storage/wallet_db.rs. Чтения сначала ждут всё поставленное писателю (чтение после записи видит её).
//! Кто вызывает: venues/bsc_dex/wallet/queue_store.rs.
//! От чего зависит: storage/db.rs, storage/wallet_db.rs, storage/ledger_db.rs (write_nowait).
//! Настройки: нет.

use chrono::Utc;
use rusqlite::{OptionalExtension, params};

use super::db::{Db, DbError};

/// Сохранённое состояние ключа (JSON). None — не сохранялось. Ошибки: база.
pub async fn load(db: &Db, venue: &str) -> Result<Option<String>, DbError> {
    let v = venue.to_string();
    // Чтение после записи в том же процессе видит её: сначала — всё поставленное писателю.
    db.wallet().flushed().await;
    db.wallet()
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

/// Ставит запись состояния ключа без ожидания (Р15.1). После коммита — зеркало в ledger.sqlite. Принимает: базу,
/// ключ, тело (JSON), обратный вызов итога (поток писателя). Ошибок нет: итог — в done.
pub fn save(
    db: &Db,
    venue: &str,
    body: String,
    done: impl FnOnce(Result<(), rusqlite::Error>) + Send + 'static,
) {
    let v = venue.to_string();
    let at = Utc::now().to_rfc3339();
    db.wallet().submit(
        move |c| {
            // Аудит 3C C3: версия назначается писателем в момент записи (прежняя + 1, монотонно по строке); задания идут
            // по порядку постановки — запись не отбрасывается; не записалось — ошибка в done.
            let n = c.execute(
                "INSERT INTO wallet_queue (venue, body, updated_at, ver) VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT(venue) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                 ver = wallet_queue.ver + 1",
                params![v, body, at],
            )?;
            written(n)
        },
        // Зеркало в ledger.sqlite ставит сам писатель после задания (storage/wallet_db.rs mirror_changed).
        done,
    );
}

/// Ровно одна строка записана — иначе ошибка (в done → WalletPersist). Ошибки: SQLite (не записано).
fn written(n: usize) -> rusqlite::Result<()> {
    if n == 1 {
        return Ok(());
    }
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!("wallet_state.sqlite: записано строк {n} вместо 1")),
    ))
}

/// Вид строки core_state с хешами отмен (решение 496).
const CANCELS: &str = "wallet_queue_cancels";

/// Хеши отмен очереди (JSON строки вида wallet_queue_cancels). None — не сохранялось. Ошибки: база.
pub async fn cancels_load(db: &Db, key: &str) -> Result<Option<String>, DbError> {
    let k = key.to_string();
    db.wallet().flushed().await;
    db.wallet()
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

/// Меняет строку хешей отмен одной транзакцией SQLite (чтение → новое тело → запись) в потоке писателя, без ожидания
/// (порядок заданий одного потока — чтение видит все прежние записи). Принимает: базу, ключ, функцию «прежнее тело →
/// новое», обратный вызов итога. Ошибок нет: итог — в done.
pub fn cancels_update(
    db: &Db,
    key: &str,
    next: impl FnOnce(Option<String>) -> String + Send + 'static,
    done: impl FnOnce(Result<(), rusqlite::Error>) + Send + 'static,
) {
    let k = key.to_string();
    let at = Utc::now().to_rfc3339();
    db.wallet().submit(
        move |c| {
            let tx = c.transaction()?;
            let old: Option<String> = tx
                .query_row(
                    "SELECT body FROM core_state WHERE kind = ?1 AND id = ?2",
                    params![CANCELS, k],
                    |r| r.get(0),
                )
                .optional()?;
            // Аудит 3C C3: версия — писателем (прежняя + 1).
            let n = tx.execute(
                "INSERT INTO core_state (kind, id, body, updated_at, ver) VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(kind, id) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                 ver = core_state.ver + 1",
                params![CANCELS, k, next(old), at],
            )?;
            written(n)?;
            tx.commit()
        },
        done,
    );
}
