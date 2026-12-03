//! Файл: api/rules.rs
//! Что делает: REST правил шлюза — список, создание, изменение (выключение = enabled:false).
//! Каждое изменение пишется в журнал.
//! Кто вызывает: интерфейс (экран «Правила»).
//! От чего зависит: api/state.rs, storage/rules.rs, gateway/rules.rs, storage/journal.
//! Настройки: нет (правила — сами по себе данные из интерфейса).
//!
//! GET /api/rules        — все правила
//! POST /api/rules       — создать (id игнорируется)
//! PUT /api/rules/{id}   — заменить правило
//! GET /api/rules/history?limit=N[&rule=ID] — история изменений (кто, когда, старое, новое), новые первыми; limit
//!      обязателен (этап 4 полного цикла, 03.12.2026; storage/rules_history.rs)
//! Два включённых правила на одно событие и одну область запрещены. «Повторить» для «результат неизвестен»
//! (OutcomeUnknown) запрещено (решение 64). Решение 230: для отказа вывода (WithdrawRejected, InvalidAddress,
//! WithdrawLocked) включённое правило «Повторить», «Стоп площадка» или «Стоп всё» не сохраняется (ядро их не применяет:
//! повтора нет, паузы нет — только предупреждение); сохранённые раньше читаются как есть, интерфейс помечает
//! «не действует: …» (причина — /api/rules/meta, codes[].inactive).
//! Правило с условием пока не применяется (формат условия — этап 5); интерфейс должен это показывать.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde_json::json;

use crate::gateway::rules::{Rule, action_kind, inactive_reason};
use crate::storage::journal::Level;
use crate::storage::rules as store;

use super::state::{ApiError, AppState, CHANGED_BY_UI};

/// Все правила. Ошибки: 500 — база.
pub async fn list(State(st): State<AppState>) -> Result<Json<Vec<Rule>>, ApiError> {
    store::list(&st.db)
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

/// Параметры истории: сколько записей (обязательно), id правила (необязательно).
#[derive(serde::Deserialize)]
pub struct HistoryQuery {
    limit: u32,
    rule: Option<i64>,
}

/// История изменений правил, новые первыми. Ошибки: 400 — нет limit (axum); 500 — база.
pub async fn history(
    State(st): State<AppState>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<serde_json::Value>>, ApiError> {
    crate::storage::rules_history::list(&st.db, q.rule, q.limit)
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

/// Создаёт правило. Возвращает: правило с id. Ошибки: 500 — база.
pub async fn create(
    State(st): State<AppState>,
    Json(rule): Json<Rule>,
) -> Result<Json<Rule>, ApiError> {
    only_active_action(&rule)?;
    no_duplicate(&st, &rule).await?;
    let saved = store::create(&st.db, rule, CHANGED_BY_UI)
        .await
        .map_err(ApiError::internal)?;
    let _ = st
        .journal
        .write(
            Level::Info,
            "rules.created",
            None,
            format!("Создано правило №{}", saved.id),
            Some(json!(saved)),
        )
        .await;
    Ok(Json(saved))
}

/// Заменяет правило. Ошибки: 404 — нет такого правила; 500 — база.
pub async fn update(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(mut rule): Json<Rule>,
) -> Result<Json<Rule>, ApiError> {
    rule.id = id;
    only_active_action(&rule)?;
    no_duplicate(&st, &rule).await?;
    let old = store::list(&st.db)
        .await
        .map_err(ApiError::internal)?
        .into_iter()
        .find(|r| r.id == id);
    let found = store::update(&st.db, rule.clone(), CHANGED_BY_UI)
        .await
        .map_err(ApiError::internal)?;
    if !found {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("Правила №{id} нет"),
        ));
    }
    let _ = st
        .journal
        .write(
            Level::Info,
            "rules.updated",
            None,
            format!("Изменено правило №{id}"),
            Some(json!({ "old": old, "new": rule })),
        )
        .await;
    Ok(Json(rule))
}

/// Действие, которое для этого кода не действует, не сохраняется (gateway/rules.rs inactive_reason): «Повторить» для
/// «результат неизвестен» (решение 64); решение 230 — «Повторить», «Стоп площадка», «Стоп всё» для отказа вывода
/// (WithdrawRejected, InvalidAddress, WithdrawLocked). Выключенное такое правило сохранить можно (выключить старое).
/// Ошибки: 400 — с причиной.
fn only_active_action(rule: &Rule) -> Result<(), ApiError> {
    let kind = action_kind(&rule.action);
    match inactive_reason(rule.event, kind) {
        Some(why) if rule.enabled => Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!(
                "Для {:?} действие «{kind}» не действует: {why} — выберите «Отменить и не пробовать» или «Только уведомить»",
                rule.event
            ),
        )),
        _ => Ok(()),
    }
}

/// Не даёт завести второе включённое правило на то же событие и ту же область:
/// иначе неясно, какое из них сработает.
/// Ошибки: 400 — такое правило уже есть; 500 — база.
async fn no_duplicate(st: &AppState, rule: &Rule) -> Result<(), ApiError> {
    if !rule.enabled {
        return Ok(());
    }
    let all = store::list(&st.db).await.map_err(ApiError::internal)?;
    match all
        .iter()
        .find(|r| r.id != rule.id && r.enabled && r.event == rule.event && r.scope == rule.scope)
    {
        Some(r) => Err(ApiError::bad(format!(
            "Уже есть включённое правило №{} на это событие и эту область — измените или выключите его",
            r.id
        ))),
        None => Ok(()),
    }
}
