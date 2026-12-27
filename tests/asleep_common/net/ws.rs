//! Файл: tests/asleep_common/net/ws.rs
//! Что делает: соединения WebSocket узла тестов решения 694: подписки, номер блока, рассылка логов тем, чьему фильтру они подходят, и
//! обрыв. Кто вызывает: tests/asleep_common/net.rs. От чего зависит: axum (ws).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::Inner;

pub(super) async fn upgrade(State(x): State<Arc<Inner>>, up: WebSocketUpgrade) -> axum::response::Response {
    // Приёмник — до ответа: лог, посланный сразу после подключения, не теряется.
    let push = x.push.subscribe();
    up.on_upgrade(move |ws| talk(x, ws, push))
}

/// Одно соединение WebSocket до обрыва.
async fn talk(x: Arc<Inner>, mut ws: WebSocket, mut push: broadcast::Receiver<Option<Value>>) {
    let mut subs: Vec<(String, Value)> = Vec::new();
    loop {
        tokio::select! {
            m = ws.recv() => {
                let Some(Ok(m)) = m else { return };
                let Message::Text(t) = m else { continue };
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                let r = match v["method"].as_str().unwrap() {
                    "eth_subscribe" => {
                        let id = format!("{:#x}", x.subs.fetch_add(1, Ordering::SeqCst) + 1);
                        subs.push((id.clone(), v["params"][1].clone()));
                        json!({"jsonrpc": "2.0", "id": v["id"], "result": id})
                    }
                    "eth_unsubscribe" => {
                        subs.retain(|s| json!(s.0) != v["params"][0]);
                        json!({"jsonrpc": "2.0", "id": v["id"], "result": true})
                    }
                    _ => x.reply(&v),
                };
                if ws.send(Message::Text(r.to_string().into())).await.is_err() {
                    return;
                }
            }
            l = push.recv() => {
                let Ok(Some(log)) = l else { return };
                for (id, f) in &subs {
                    if fits(&f["address"], &log["address"]) && fits(&f["topics"][0], &log["topics"][0]) {
                        let note = json!({"jsonrpc": "2.0", "method": "eth_subscription", "params": {"subscription": id, "result": log}});
                        if ws.send(Message::Text(note.to_string().into())).await.is_err() {
                            return;
                        }
                    }
                }
            }
        }
    }
}

/// Подходит ли значение условию фильтра: одно, список или «любое» (нет условия).
fn fits(want: &Value, have: &Value) -> bool {
    let same = |w: &Value| w.as_str().unwrap().eq_ignore_ascii_case(have.as_str().unwrap());
    match want {
        Value::Null => true,
        Value::Array(l) => l.iter().any(same),
        one => same(one),
    }
}
