//! Файл: api/manual_gas.rs
//! Что делает: решение 497 (M1, spec-T Г) — вопросы «Продать?» при цене газа выше потолка для окна экрана «Ручное
//! управление»: первые (итог команды продажи, ждут ответа) и повторные (продажа не вошла за срок, трекер держит nonce).
//! Ответ — POST /api/manual/command {"action": {"GasConfirm"|"GasConfirmNo": {deal, nonce}}} (та же команда ядра).
//! Кто вызывает: интерфейс (components/GasConfirm.svelte).
//! От чего зависит: core/manual_gas.rs.
//! Настройки: нет.
//!
//! GET /api/manual/gas — {first: [GasNeed], again: [{deal, nonce, need_gwei}]}

use axum::Json;
use serde_json::{Value, json};

/// Ждущие вопросы. Ошибок нет.
pub async fn get() -> Json<Value> {
    let again: Vec<Value> = crate::core::manual_gas::reasks()
        .into_iter()
        .map(|(deal, nonce, g)| json!({ "deal": deal, "nonce": nonce, "need_gwei": g }))
        .collect();
    Json(json!({ "first": crate::core::manual_gas::all(), "again": again }))
}
