//! Файл: api/signal_log.rs
//! Что делает: этап 3 полного цикла — состояние журнала сигналов и решений без свёртки для «Живого экрана»: включён ли,
//! ждут записи, записано, потеряно (очередь signal_log.queue_max полна), не записано из-за места, занято байт, почему
//! поток записи не пишет.
//! Кто вызывает: интерфейс (ui/src/components/SignalLogStatus.svelte).
//! От чего зависит: api/state.rs, core/signal_rec.rs (status).
//! Настройки: нет (signal_log.* — экран «Настройки», категория «Журнал сигналов»).
//!
//! GET /api/signal_log — {enabled, queued, written, lost, no_space, used_bytes, off}

use axum::Json;
use axum::extract::State;
use serde_json::Value;

use super::state::AppState;

/// Состояние журнала сигналов. Ошибок нет.
pub async fn status(State(st): State<AppState>) -> Json<Value> {
    Json(arb_status(&st))
}

/// Состояние из ядра. Ошибок нет.
fn arb_status(st: &AppState) -> Value {
    crate::core::signal_rec::status(&st.core)
}
