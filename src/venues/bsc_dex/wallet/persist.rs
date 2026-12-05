//! Файл: venues/bsc_dex/wallet/persist.rs
//! Что делает: решение 497 (W1, Р16.3) — итог асинхронной записи состояния кошелька (storage/wallet_db.rs): счёт ошибок
//! подряд по ключу очереди кошелька и запись журнала — wallet.persist_failed (Error) на первой ошибке серии,
//! wallet.persist_ok (Info) на первой удаче после серии. Причина — по коду ошибки SQLite
//! (https://www.sqlite.org/rescode.html): SQLITE_FULL — место на диске; BUSY/LOCKED — база занята;
//! READONLY/PERM/CANTOPEN — права на файл; IOERR/CORRUPT — диск или файл повреждён; иначе — другое.
//! Событие ядру WalletPersist, алерт Telegram и ворота wallet.persist_errors_max — не сделаны (docs/ROADMAP.md, 497).
//! Кто вызывает: wallet/queue_store.rs (save_checked, cancels_add_at).
//! От чего зависит: ctx.rs (журнал), rusqlite (коды ошибок), tokio (Handle — итог приходит в потоке писателя).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::json;

use crate::storage::journal::Level;

use super::super::ctx::Ctx;

/// Ошибок записи подряд по ключу очереди кошелька.
static STREAK: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

/// Обратный вызов итога записи для ключа. Принимает: окружение (журнал), ключ очереди. Возвращает: функцию итога
/// (вызывается в потоке писателя; запись журнала — задачей рантайма, захваченного здесь). Ошибок нет.
pub fn done(ctx: &Ctx, key: &str) -> impl FnOnce(Result<(), rusqlite::Error>) + Send + 'static {
    let (ctx, key) = (ctx.clone(), key.to_string());
    let rt = tokio::runtime::Handle::try_current().ok();
    move |r| {
        let line = account(&key, r.as_ref().err());
        if let (Some((level, kind, text, streak)), Some(rt)) = (line, rt) {
            rt.spawn(async move {
                let data = json!({ "key": key, "streak": streak });
                ctx.log(level, kind, text, Some(data)).await;
            });
        }
    }
}

/// Учёт итога: (уровень, вид, текст, серия) — когда нужна запись журнала. Ошибок нет.
fn account(key: &str, err: Option<&rusqlite::Error>) -> Option<(Level, &'static str, String, u64)> {
    let mut m = STREAK.lock().unwrap_or_else(|p| p.into_inner());
    let n = m.entry(key.to_string()).or_insert(0);
    match err {
        Some(e) => {
            *n += 1;
            (*n == 1).then(|| {
                let text = format!(
                    "Состояние кошелька {key} не записано в wallet_state.sqlite: {} ({e})",
                    reason(e)
                );
                (Level::Error, "wallet.persist_failed", text, *n)
            })
        }
        None => {
            let was = std::mem::take(n);
            (was > 0).then(|| {
                let text = format!(
                    "Запись состояния кошелька {key} восстановлена после {was} ошибок подряд"
                );
                (Level::Info, "wallet.persist_ok", text, was)
            })
        }
    }
}

/// Причина ошибки записи по коду SQLite. Ошибок нет.
pub fn reason(e: &rusqlite::Error) -> &'static str {
    use rusqlite::ErrorCode as C;
    match e.sqlite_error_code() {
        Some(C::DiskFull) => "нет места на диске",
        Some(C::DatabaseBusy | C::DatabaseLocked) => "база занята",
        Some(C::ReadOnly | C::PermissionDenied | C::CannotOpen) => "нет прав на файл",
        Some(C::SystemIoFailure | C::DatabaseCorrupt) => "диск или файл повреждён",
        _ => "другое",
    }
}
