//! Файл: tests/multicur_pairs_common/feed.rs
//! Что делает: локальный WebSocket стенда решения 770: пишет, что прислал адаптер, и, если просят, на подписку отдаёт кадры стакана
//! подписанной пары. Кадры — записанные 29.12.2026 (tests/data/two_quotes_2026-12-29): MEXC —
//! двоичный protobuf, BingX и HTX — текст, который здесь снова сжат GZIP, как его шлёт биржа. Кадры Bybit и Binance СОСТАВЛЕНЫ по документации
//! (каналы orderbook.50 и <symbol>@depth20@100ms): GitHub они не отвечают. Кадры пары обмена — запись swap_quotes_2026-12-29 (BingX, Poloniex).
//! Кто вызывает: tests/multicur_pairs_common/mod.rs, tests/multicur_orders_770.rs. От чего зависит: tokio_tungstenite, flate2.

use std::io::Write;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{REC, Sent, coin, symbol, topic};
use crate::cex_public_common::read;

/// Кадр стакана: символ пары и содержимое.
#[derive(Clone)]
pub struct Frame {
    pub symbol: String,
    /// Имя пары в сообщениях потока.
    topic: String,
    /// Читаемый вид кадра: у двоичного — его байты как текст.
    pub text: String,
    pub wire: Message,
}

/// Кадр, составленный по документации; числа у пар разные.
fn made(v: &str, symbol: &str, usdc: bool) -> String {
    let (bids, asks) = if usdc { (json!([["1.511", "548.18"], ["1.51", "33.7"]]), json!([["1.513", "18.4"]])) } else { (json!([["1.514", "685.22"], ["1.513", "44.9"]]), json!([["1.516", "15.63"]])) };
    let m = match v {
        "bybit" => json!({"topic": format!("orderbook.50.{symbol}"), "type": "snapshot", "ts": 1798528000000i64,
                          "data": {"s": symbol, "b": bids, "a": asks, "u": 7, "seq": 70}, "cts": 1798528000000i64}),
        _ => json!({"stream": format!("{}@depth20@100ms", symbol.to_lowercase()), "data": {"lastUpdateId": 7, "bids": bids, "asks": asks}}),
    };
    m.to_string()
}

/// Кадры обеих пар монеты в порядке прихода.
pub fn frames(v: &str) -> Vec<Frame> {
    let pairs = [symbol(v, coin(v), "USDT"), symbol(v, coin(v), "USDC")];
    if ["bybit", "binance"].contains(&v) {
        let one = |s: &String| {
            let text = made(v, s, *s == pairs[1]);
            Frame { symbol: s.clone(), topic: s.clone(), wire: Message::Text(text.clone().into()), text }
        };
        return pairs.iter().map(one).collect();
    }
    let file = if v == "mexc" { "mexc_ws.hex".to_string() } else { format!("{v}_ws.jsonl") };
    let all = read(format!("{REC}/{file}")).unwrap();
    let named = ["USDT", "USDC"].map(|q| (symbol(v, coin(v), q), topic(v, coin(v), q)));
    all.lines().filter_map(|l| frame(v, l, &named)).collect()
}

/// Кадры пары обмена USDC ↔ USDT (tests/data/swap_quotes_2026-12-29): записаны у BingX и Poloniex, у остальных — нет.
fn swap_frames(v: &str) -> Vec<Frame> {
    if !["bingx", "poloniex"].contains(&v) {
        return vec![];
    }
    let (t, q) = if v == "poloniex" { ("USDT", "USDC") } else { ("USDC", "USDT") };
    let pair = (symbol(v, t, q), topic(v, t, q));
    let all = read(format!("tests/data/swap_quotes_2026-12-29/{v}_ws.jsonl")).unwrap();
    all.lines().filter_map(|l| frame(v, l, std::slice::from_ref(&pair))).collect()
}

/// Строка записи → кадр; None — ответ на подписку или чужой кадр.
fn frame(v: &str, line: &str, pairs: &[(String, String)]) -> Option<Frame> {
    if v == "mexc" {
        let bytes = hex::decode(line).ok()?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        let (symbol, topic) = pairs.iter().find(|(_, t)| text.contains(t.as_str()))?.clone();
        return Some(Frame { symbol, topic, text, wire: Message::Binary(bytes.into()) });
    }
    let x: Value = serde_json::from_str(line).ok()?;
    let book = line.contains("\"bids\"") || line.contains("\"event\":\"depth@");
    let ((symbol, topic), text) = (pairs.iter().find(|(_, t)| line.contains(t.as_str()))?.clone(), line.to_string());
    if !book || x["event"] == "subscribe" {
        return None;
    }
    let wire = if ["bingx", "htx"].contains(&v) {
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(line.as_bytes()).unwrap();
        Message::Binary(z.finish().unwrap().into())
    } else {
        Message::Text(line.to_string().into())
    };
    Some(Frame { symbol, topic, text, wire })
}

/// Просит ли сообщение подписку (не отписку и не ping).
fn subscribes(m: &str) -> bool {
    let low = m.to_lowercase();
    !low.contains("unsub") && (low.contains("subscri") || low.contains("\"sub\""))
}

/// Локальный WebSocket. Принимает: биржу, отдавать ли кадры. Возвращает: адрес, что прислал адаптер.
pub async fn ws(v: &'static str, give: bool) -> (String, Sent) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", l.local_addr().unwrap());
    let sent = Sent::default();
    let all = sent.clone();
    let frames = if give { frames(v).into_iter().chain(swap_frames(v)).collect() } else { vec![] };
    tokio::spawn(async move {
        let mut n = 0;
        while let Ok((s, _)) = l.accept().await {
            n += 1;
            let (all, n, frames) = (all.clone(), n, frames.clone());
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else { return };
                if v == "kucoin" {
                    let _ = ws.send(Message::Text(json!({"id": "w", "type": "welcome"}).to_string().into())).await;
                }
                while let Some(Ok(m)) = ws.next().await {
                    let Message::Text(m) = m else { continue };
                    all.lock().unwrap().push((n, m.to_string()));
                    if !subscribes(&m) {
                        continue;
                    }
                    if v == "kucoin" && give {
                        let x: Value = serde_json::from_str(&m).unwrap();
                        let _ = ws.send(Message::Text(json!({"id": x["id"], "type": "ack"}).to_string().into())).await;
                    }
                    let low = m.to_lowercase();
                    for f in frames.iter().filter(|f| low.contains(&f.topic.to_lowercase())) {
                        let _ = ws.send(f.wire.clone()).await;
                    }
                }
            });
        }
    });
    (url, sent)
}
