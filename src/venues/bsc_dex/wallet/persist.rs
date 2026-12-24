//! Файл: venues/bsc_dex/wallet/persist.rs
//! Что делает: решение 497 (W1, Р16.3) — итог асинхронной записи состояния кошелька (storage/wallet_db.rs): счёт ошибок
//! подряд по ключу очереди кошелька и запись журнала — wallet.persist_failed (Error) на первой ошибке серии,
//! wallet.persist_ok (Info) на первой удаче после серии. Причина — по коду ошибки SQLite
//! (https://www.sqlite.org/rescode.html): SQLITE_FULL — место на диске; BUSY/LOCKED — база занята;
//! READONLY/PERM/CANTOPEN — права на файл; IOERR/CORRUPT — диск или файл повреждён; иначе — другое.
//! Событие ядру WalletPersist (тревога и ворота — core/wallet_persist.rs) — на каждой ошибке и на первой удаче после
//! серии, через счётчики каналов площадки (Stats, зарегистрированы set_stats из parts.rs).
//! Кто вызывает: wallet/queue_store.rs (save_checked, cancels_add_at), exec/settlement_swap.rs, hashflow/dispatch.rs;
//! parts.rs (set_stats).
//! От чего зависит: ctx.rs (журнал), rusqlite (коды ошибок), tokio (Handle — итог приходит в потоке писателя).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::json;

use crate::storage::journal::Level;

use super::super::ctx::Ctx;

/// Куда слать событие ядру по площадке (счётчики каналов — у них канал ядра, решение 333).
static OUT: LazyLock<Mutex<HashMap<String, super::super::send::stats::Stats>>> =
    LazyLock::new(Default::default);

/// Регистрирует канал событий площадки. Принимает: id площадки, счётчики каналов. Ошибок нет.
pub fn set_stats(venue: &str, stats: super::super::send::stats::Stats) {
    OUT.lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(venue.to_string(), stats);
}

/// Канал событий площадки, зарегистрированный set_stats (решение 628: pools/impl_change.rs). None — подписки ещё не было.
pub fn stats(venue: &str) -> Option<super::super::send::stats::Stats> {
    OUT.lock().unwrap_or_else(|p| p.into_inner()).get(venue).cloned()
}

/// Ошибок записи подряд по ключу очереди кошелька.
static STREAK: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

/// Обратный вызов итога записи для ключа. Принимает: окружение (журнал), ключ очереди. Возвращает: функцию итога
/// (вызывается в потоке писателя; запись журнала — задачей рантайма, захваченного здесь). Ошибок нет.
pub fn done(ctx: &Ctx, key: &str) -> impl FnOnce(Result<(), rusqlite::Error>) + Send + 'static {
    let (ctx, key) = (ctx.clone(), key.to_string());
    let rt = tokio::runtime::Handle::try_current().ok();
    let venue = ctx.venue();
    let acc = ctx.account.clone().map(crate::core::types::DexAccountId);
    move |r| {
        let err = r.as_ref().err();
        let (line, event) = account(&key, err);
        if let Some(streak) = event {
            let ev = crate::core::types::WalletPersist {
                venue: venue.clone(),
                account: acc,
                key: key.clone(),
                ok: err.is_none(),
                reason: err.map(|e| reason(e).to_string()),
                text: err.map(|e| e.to_string()).unwrap_or_default(),
                streak,
            };
            let out = OUT
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&venue.0)
                .cloned();
            if let Some(stats) = out {
                stats.emit(crate::gateway::events::MarketEvent::WalletPersist(ev));
            }
        }
        if let (Some((level, kind, text, streak)), Some(rt)) = (line, rt) {
            rt.spawn(async move {
                let data = json!({ "key": key, "streak": streak });
                ctx.log(level, kind, text, Some(data)).await;
            });
        }
    }
}

/// Учёт итога. Возвращает: (запись журнала, если нужна; серия для события ядру — на каждой ошибке и на первой удаче
/// после серии). Ошибок нет.
type Line = (Level, &'static str, String, u64);
fn account(key: &str, err: Option<&rusqlite::Error>) -> (Option<Line>, Option<u64>) {
    let mut m = STREAK.lock().unwrap_or_else(|p| p.into_inner());
    let n = m.entry(key.to_string()).or_insert(0);
    match err {
        Some(e) => {
            *n += 1;
            let line = (*n == 1).then(|| {
                let text = format!(
                    "Состояние кошелька {key} не записано в wallet_state.sqlite: {} ({e})",
                    reason(e)
                );
                (Level::Error, "wallet.persist_failed", text, *n)
            });
            (line, Some(*n))
        }
        None => {
            let was = std::mem::take(n);
            if was == 0 {
                return (None, None);
            }
            let text =
                format!("Запись состояния кошелька {key} восстановлена после {was} ошибок подряд");
            (
                Some((Level::Info, "wallet.persist_ok", text, was)),
                Some(was),
            )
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
