//! Файл: api/notify_queue.rs
//! Что делает: решение 497 (spec-T А, блок «Очередь Telegram» экрана «Уведомления») — состояние очереди уведомлений:
//! длина каждой полосы (важная, повтор алерта, обычная), чаты на паузе 429 (сколько секунд ещё), потерь за сутки и с
//! запуска, открытых алертов застревания кошельков.
//! Кто вызывает: интерфейс (pages/Notifications.svelte).
//! От чего зависит: notify/queue.rs, notify/chat_pace.rs, notify/queue_alert.rs.
//! Настройки: нет.
//!
//! GET /api/notify/queue — {urgent, repeat, normal, paused: [{chat, secs}], lost_day, lost_total, stalled}

use axum::Json;
use serde_json::{Value, json};

/// Состояние очереди уведомлений. Ошибок нет.
pub async fn get() -> Json<Value> {
    let (urgent, repeat, normal) = crate::notify::queue::depths();
    let paused: Vec<Value> = crate::notify::chat_pace::paused()
        .into_iter()
        .map(|(chat, secs)| json!({ "chat": chat, "secs": secs }))
        .collect();
    Json(json!({
        "urgent": urgent, "repeat": repeat, "normal": normal, "paused": paused,
        "lost_day": crate::notify::queue::lost_day(), "lost_total": crate::notify::queue::lost_total(),
        "stalled": crate::notify::queue_alert::open_count(),
    }))
}
