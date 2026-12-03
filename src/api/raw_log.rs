//! Файл: api/raw_log.rs
//! Что делает: состояние сырого журнала для интерфейса (этап 2 полного цикла, 03.12.2026): сколько записей ждёт диска,
//! потери по площадке и виду («msg» — сообщения площадок, «node_rpc» — ответы узла), время постановки ответа узла в
//! очередь (число, среднее и максимум, мкс) — замер того, что запись не задерживает путь сделки.
//! GET /api/raw-log → {queued, lost: [{venue, kind, lost}], node_enqueue: {count, avg_us, max_us}}; журнал не
//! установлен — 503 «нет данных».
//! Кто вызывает: интерфейс (экран «Журнал», components/RawLogState.svelte).
//! От чего зависит: storage/raw_log.rs (RawLog::snapshot), api/state.rs.
//! Настройки: нет.

use axum::Json;
use axum::http::StatusCode;
use serde_json::Value;

use super::state::ApiError;

/// Счётчики сырого журнала процесса. Ошибки: 503 — журнал не запущен.
pub async fn state() -> Result<Json<Value>, ApiError> {
    crate::storage::raw_log::RawLog::snapshot()
        .map(Json)
        .ok_or_else(|| {
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "нет данных: сырой журнал не запущен".to_string(),
            )
        })
}
