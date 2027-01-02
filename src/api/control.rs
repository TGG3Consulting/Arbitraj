//! Файл: api/control.rs
//! Что делает: экраны «Ручное управление» (застрявшие монеты, «Беру на себя», «Вернуть боту», решение 37)
//! и «Статистика газа» (по монетам, решение 36) — данные и команды ядра.
//! Кто вызывает: интерфейс (экраны «Ручное управление», «Статистика газа»).
//! От чего зависит: api/state.rs, core (Core::manual, Core::command, Core::gas_stats), core/gas_ticker.rs, core/types.
//! Настройки: нет (режим застрявших монет — stuck.*, экран «Настройки»).
//!
//! GET  /api/manual          — {alerts: [StuckAlert], holdings: [ManualHolding], halted: [Deal] (решение 100),
//!                              usdt: [Deal] — «USDT не вернулись» (решение 163), records: [ManualRecord] (решение 156)}
//! POST /api/manual/command  — {action: ManualAction} → {ok, details}
//! GET  /api/gas-stats       — [CoinGasStats + gas: тикер газа сети монеты или null]

use axum::Json;
use axum::extract::State;
use chrono::Utc;
use serde::Deserialize;

use crate::core::types::{CoinGasStats, CommandSource, ManualAction, ManualCommand};
use crate::gateway::contract::ConnectionCheck;

use super::state::AppState;

/// Алерты застрявших монет и монеты «Беру на себя». Ошибок нет.
pub async fn manual(State(st): State<AppState>) -> Json<serde_json::Value> {
    Json(st.core.manual())
}

/// Тело команды.
#[derive(Deserialize)]
pub struct CommandBody {
    action: ManualAction,
}

/// Read-only estimate for an existing sale button. It neither creates a ticket nor sends an order.
/// Решение 770: action — та же команда с пределом, который назвала оценка (core/shown_net.rs): её и посылает «Да». Предел не менялся — поля нет, и ответ прежний. Вторая кнопка, за валюту возврата, —
/// в самой записи.
pub async fn sale_preview(
    State(st): State<AppState>,
    Json(mut b): Json<CommandBody>,
) -> Json<SalePreview> {
    let sent = b.action.clone();
    let asked = st.core.sale_question(&mut b.action).await;
    let result = asked.map_or_else(|| Err("У этой команды нет оценки продажи".into()), |q| q.text);
    let (ok, details) = match result {
        Ok(text) => (true, text),
        Err(why) => (false, why),
    };
    Json(SalePreview { ok, details, action: Some(b.action).filter(|a| *a != sent) })
}

/// Ответ sale_preview.
#[derive(serde::Serialize)]
pub struct SalePreview {
    ok: bool,
    details: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<ManualAction>,
}

/// Команда человека из интерфейса (источник — CommandSource::Ui). Ядро пишет её в журнал.
/// Принимает: действие. Возвращает: {ok, details}. Ошибки: 400/422 — неверное тело (разбор axum).
pub async fn command(
    State(st): State<AppState>,
    Json(b): Json<CommandBody>,
) -> Json<ConnectionCheck> {
    let cmd = ManualCommand {
        action: b.action,
        source: CommandSource::Ui,
        by: None,
        at: Utc::now(),
    };
    Json(match st.core.command(cmd).await {
        Ok(details) => ConnectionCheck { ok: true, details },
        Err(details) => ConnectionCheck { ok: false, details },
    })
}

/// Статистика газа по монетам. Аудит 28.11.2026: к каждой строке — поле gas, тикер газа сети монеты
/// (core/gas_ticker.rs of_asset: dex.gas_ticker площадки DEX сети — BNB у BSC, ETH у Base/Ethereum; не задана — null)
/// для подписи столбцов газа. Ошибок нет.
pub async fn gas_stats(State(st): State<AppState>) -> Json<Vec<serde_json::Value>> {
    let rows: Vec<CoinGasStats> = st.core.gas_stats();
    Json(
        rows.into_iter()
            .map(|r| {
                let gas = crate::core::gas_ticker::of_asset(&st.core, &r.asset).ok();
                let mut v = serde_json::to_value(&r).unwrap_or_default();
                if let Some(o) = v.as_object_mut() {
                    o.insert("gas".into(), serde_json::json!(gas));
                }
                v
            })
            .collect(),
    )
}
