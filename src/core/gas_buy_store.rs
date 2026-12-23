//! Файл: core/gas_buy_store.rs
//! Что делает: решение 497, аудит code-audit-2 М2 — этапы «Купить газ» (core/gas_buy.rs) в wallet_state.sqlite
//! (таблица core_state, kind = gas_buy, id = кошелёк): запись — писателем кошелька без ожидания коммита (Р15.1),
//! чтение — при запуске (core/ledger_load.rs), чтобы после перезапуска «Повторить вывод» видел купленный, но не
//! выведенный газ, а «исход неизвестен» продолжал запрещать новую покупку и повтор вывода. Метка busy не хранится.
//! Решение 611: save_now — с ожиданием коммита, до покупки и до вывода; при запуске прерванный шаг — «исход неизвестен».
//! Ошибка записи — журнал процесса (tracing::error) и запись core.gas_buy_persist (Error) в журнал.
//! Кто вызывает: core/gas_buy.rs (save), core/ledger_load.rs (load).
//! От чего зависит: storage/wallet_db.rs, engine.rs.
//! Настройки: нет.

use std::collections::HashMap;

use rusqlite::params;

use super::engine::Core;
use super::gas_buy::Buy;

const KIND: &str = "gas_buy";

/// Пишет этап покупки кошелька (None — запись снята). Принимает: ядро, кошелёк, покупка. Ошибок нет (итог — в лог).
pub fn save(core: &Core, wallet: &str, b: Option<&Buy>) {
    let (w, body) = (
        wallet.to_string(),
        b.and_then(|b| serde_json::to_string(b).ok()),
    );
    let at = chrono::Utc::now().to_rfc3339();
    let rt = tokio::runtime::Handle::try_current().ok();
    let c = core.clone();
    core.inner.deps.db.wallet().submit(
        move |conn| {
            match body {
                Some(body) => conn.execute(
                    "INSERT INTO core_state(kind,id,body,updated_at) VALUES (?1,?2,?3,?4)
                     ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body, updated_at=excluded.updated_at",
                    params![KIND, w, body, at],
                ),
                None => conn.execute(
                    "DELETE FROM core_state WHERE kind=?1 AND id=?2",
                    params![KIND, w],
                ),
            }
            .map(|_| ())
        },
        move |r| {
            if let Err(e) = r {
                tracing::error!(%e, "wallet_state.sqlite: этап «Купить газ» не записан");
                if let Some(rt) = rt {
                    rt.spawn(async move {
                        c.inner
                            .deps
                            .log(
                                crate::storage::journal::Level::Error,
                                "core.gas_buy_persist",
                                None,
                                format!("Этап «Купить газ» не записан в wallet_state.sqlite: {e}"),
                                None,
                            )
                            .await;
                    });
                }
            }
        },
    );
}

/// Решение 611: пишет этап и ждёт коммита — до шага с деньгами. Принимает: ядро, кошелёк, покупку. Ошибки: база.
pub async fn save_now(core: &Core, wallet: &str, b: &Buy) -> Result<(), String> {
    let (w, at) = (wallet.to_string(), chrono::Utc::now().to_rfc3339());
    let body = serde_json::to_string(b).map_err(|e| e.to_string())?;
    let write = core.inner.deps.db.wallet().write(move |conn| {
        conn.execute(
            "INSERT INTO core_state(kind,id,body,updated_at) VALUES (?1,?2,?3,?4)
             ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body, updated_at=excluded.updated_at",
            params![KIND, w, body, at],
        )
        .map(|_| ())
    });
    write.await.map_err(|e| e.to_string())
}

/// Читает этапы покупок при запуске. Принимает: ядро. Возвращает: кошелёк → покупка (busy = false). Ошибки: текст.
pub async fn load(core: &Core) -> Result<HashMap<String, Buy>, String> {
    core.inner
        .deps
        .db
        .wallet()
        .read(|c| {
            let mut st = c.prepare("SELECT id, body FROM core_state WHERE kind=?1")?;
            let rows = st
                .query_map(params![KIND], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
        .map_err(|e| e.to_string())
        .map(|rows| {
            rows.into_iter()
                .filter_map(|(w, b)| {
                    let mut buy: Buy = serde_json::from_str(&b).ok()?;
                    buy.busy = false;
                    buy.stage = super::gas_buy::stage::after_restart(buy.stage);
                    Some((w, buy))
                })
                .collect()
        })
}
