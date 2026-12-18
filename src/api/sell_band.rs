//! Файл: api/sell_band.rs
//! Что делает: решение 521 — для окна экрана «Ручное управление»: ручные кнопки продажи, остановленные коридором цены
//! биржи (core/sell_band.rs: ключ, биржа, монета, количество, граница, нужная цена, лучший покупатель, текст), и
//! показанные убытки «Продать по рынку», ждущие «Да» (core/sell_band_cmd.rs). Кнопки — POST /api/manual/command
//! {"action": {"SellBandBest"|"SellBandMarket"|"SellBandConfirm": {"key": …}}} (та же команда ядра, что у Telegram).
//! Кто вызывает: интерфейс (components/SellBand.svelte).
//! От чего зависит: core/sell_band.rs, core/sell_band_cmd.rs.
//! Настройки: нет.
//!
//! GET /api/manual/sell-band — {blocks: [Block], tickets: [Ticket]}

use axum::Json;
use serde_json::{Value, json};

/// Остановленные кнопки и ждущие подтверждения. Ошибок нет.
pub async fn get() -> Json<Value> {
    Json(json!({
        "blocks": crate::core::sell_band::all(),
        "tickets": crate::core::sell_band_cmd::tickets(),
    }))
}
