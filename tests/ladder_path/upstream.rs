//! Файл: tests/ladder_path/upstream.rs
//! Что делает: запрос публичному узлу при записи сквозных тестов — с повторами, пока узел занят. Проигрывание сюда не ходит.
//! Кто вызывает: tests/ladder_path/node.rs. От чего зависит: reqwest.

use std::time::Duration;

use serde_json::{Value, json};

/// Ответы узла, после которых запрос повторяется.
const BUSY: &[&str] = &["rate limit", "too many", "historical state", "missing trie node", "header not found", "timeout", "sending request", "no backend", "over capacity"];

/// Запрос публичному узлу с повторами (лимит, обрыв, узел балансировщика без состояния блока). Паника — 60 неудач.
pub async fn ask(http: &reqwest::Client, url: &str, method: &str, params: &Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let mut last = String::new();
    for k in 0..60u64 {
        tokio::time::sleep(Duration::from_millis(if k == 0 { 150 } else { (300 * k).min(4000) })).await;
        let got = match http.post(url).json(&body).send().await {
            Ok(r) => r.json::<Value>().await.unwrap_or(Value::Null),
            Err(e) => json!({"error": {"message": e.to_string()}}),
        };
        let busy = |t: String| BUSY.iter().any(|m| t.to_lowercase().contains(m));
        if got.get("result").is_some() || got.get("error").is_some_and(|e| !busy(e.to_string())) {
            return got;
        }
        last = got.to_string();
    }
    panic!("{method}: узел не ответил: {last}");
}
