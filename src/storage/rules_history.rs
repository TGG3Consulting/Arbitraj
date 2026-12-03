//! Файл: storage/rules_history.rs
//! Что делает: чтение истории изменений правил шлюза (этап 4 полного цикла, решение владельца 03.12.2026): кто, когда,
//! старое и новое правило — как история настроек (settings/history.rs). Пишет историю storage/rules.rs (create, update)
//! в той же транзакции, что и само изменение.
//! Кто вызывает: api/rules.rs (GET /api/rules/history — экран «Правила шлюза», блок «История изменений»).
//! От чего зависит: storage/db.rs (таблица rules_history).
//! Настройки: нет. Сколько записей читать — задаёт интерфейс (PageSize).

use rusqlite::params;
use serde_json::{Value, json};

use super::db::{Db, DbError};

/// История изменений правил, новые первыми. Принимает: базу, id правила (None — все), сколько записей.
/// Возвращает: [{rule_id, old, new, by, at}] (old = null — правило создано). Ошибки: база.
pub async fn list(db: &Db, rule_id: Option<i64>, limit: u32) -> Result<Vec<Value>, DbError> {
    db.call(move |c| {
        let mut st = c.prepare(
            "SELECT rule_id, old_body, new_body, changed_by, changed_at FROM rules_history
             WHERE (?1 IS NULL OR rule_id = ?1) ORDER BY id DESC LIMIT ?2",
        )?;
        let it = st.query_map(params![rule_id, limit], |r| {
            Ok(json!({
                "rule_id": r.get::<_, i64>(0)?,
                "old": parse(r.get(1)?),
                "new": parse(r.get(2)?),
                "by": r.get::<_, String>(3)?,
                "at": r.get::<_, String>(4)?,
            }))
        })?;
        it.collect()
    })
    .await
}

/// Тело правила из истории (JSON-текст) → JSON. Повреждённый текст отдаётся строкой как есть; None — null.
fn parse(text: Option<String>) -> Value {
    match text {
        Some(t) => serde_json::from_str(&t).unwrap_or(Value::String(t)),
        None => Value::Null,
    }
}
