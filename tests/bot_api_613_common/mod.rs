//! Файл: tests/bot_api_613_common/mod.rs
//! Что делает: локальный сервер вместо api.telegram.org — отвечает по документации Bot API («Making requests»: ok, result) и
//! запоминает запросы. Кто вызывает: tests/telegram_second_ask_613.rs, core_stop_notice_621.rs. От чего зависит: tokio.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Запросы к Bot API: (метод, параметры). Номер сообщения sendMessage — его место в списке плюс один.
pub type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// Полный HTTP-запрос: (путь, тело).
async fn read(s: &mut tokio::net::TcpStream) -> Option<(String, String)> {
    let mut all = vec![];
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = s.read(&mut buf).await.ok().filter(|n| *n > 0)?;
        all.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&all).to_string();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let head = head.to_ascii_lowercase();
        let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: "))?.trim().parse().ok()?;
        if body.len() >= len {
            return Some((text.split(' ').nth(1)?.to_string(), body.to_string()));
        }
    }
}

/// Сервер на адресе-петле. Возвращает: его адрес и список запросов.
pub async fn bot_api() -> (String, Calls) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let calls = Calls::default();
    let log = calls.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let Some((path, body)) = read(&mut s).await else {
                continue;
            };
            let method = path.rsplit('/').next().unwrap_or_default().to_string();
            let n = {
                let mut all = log.lock().unwrap();
                all.push((method.clone(), serde_json::from_str(&body).unwrap()));
                all.len()
            };
            let result = if method == "answerCallbackQuery" { json!(true) } else { json!({ "message_id": n }) };
            let text = json!({ "ok": true, "result": result }).to_string();
            let r = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
            let _ = s.write_all(r.as_bytes()).await;
        }
    });
    (url, calls)
}
