//! Файл: tests/credit_visible_522_live/serve.rs
//! Что делает: локальный HTTP-сервер стенда решения 522 (ответы — шапка tests/credit_visible_522_live/mod.rs).
//! Кто вызывает: tests/credit_visible_522_live/mod.rs (start).
//! От чего зависит: tokio, serde_json; Stand.

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::Stand;

/// Ответ сервера (шапка mod.rs). Принимает: путь, ячейку. Возвращает: (статус, тело).
fn answer(path: &str, s: &Stand) -> (&'static str, String) {
    let body = super::body(&s.balance.lock().unwrap());
    if path.starts_with("/v1/account/accounts?") || path == "/v1/account/accounts" {
        // Список счетов — поля data.id, data.type, data.state того же записанного ответа баланса (README данных).
        let v: Value = serde_json::from_str(&body).unwrap();
        let d = &v["data"];
        let a = json!({"status": "ok", "data": [{"id": d["id"], "type": d["type"], "subtype": "", "state": d["state"]}]});
        return ("200 OK", a.to_string());
    }
    if path.starts_with("/v1/account/accounts/") && path.contains("/balance") {
        s.hits.lock().unwrap().push(std::time::Instant::now());
        let Some(m) = s.mcrt.lock().unwrap().clone() else {
            return ("200 OK", body);
        };
        let mut v: Value = serde_json::from_str(&body).unwrap();
        for r in v["data"]["list"].as_array_mut().unwrap() {
            if r["currency"] == "mcrt" && r["type"] == "trade" {
                r["balance"] = json!(m);
            }
        }
        return ("200 OK", v.to_string());
    }
    ("404 Not Found", "{}".to_string())
}

/// Запрос целиком (заголовки; тела у GET нет). Возвращает: путь.
async fn request(c: &mut tokio::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        let n = c.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if String::from_utf8_lossy(&buf).contains("\r\n\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    text.split_whitespace().nth(1).unwrap_or("").to_string()
}

/// Локальный сервер. Возвращает: адрес.
pub async fn serve(s: Stand) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = l.accept().await else {
                return;
            };
            let s = s.clone();
            tokio::spawn(async move {
                let path = request(&mut c).await;
                let (code, body) = answer(&path, &s);
                let r = format!(
                    "HTTP/1.1 {code}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = c.write_all(r.as_bytes()).await;
            });
        }
    });
    addr
}
