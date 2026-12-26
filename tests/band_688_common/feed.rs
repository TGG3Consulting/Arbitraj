//! Файл: tests/band_688_common/feed.rs
//! Что делает: свежий стакан в памяти настоящих адаптеров Phemex и XT — локальный WebSocket отдаёт ЗАПИСАННЫЙ 24.12.2026 кадр CAKE
//! (tests/data/cex_public_2026-12-24) после подписки. Ставка комиссии Phemex составлена по документации. У CoinEx записи потока
//! нет — её стакан здесь не проверяется (docs/TASKS.md, решение 688).
//! Кто вызывает: tests/band_book_688.rs. От чего зависит: tokio_tungstenite, tests/{cex_public_common,band_688_common}.

use std::sync::Arc;
use std::time::Duration;

use arb::core::types::Side;
use arb::gateway::contract::Venue;
use arb::settings::value::Scope;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{ask, venue};
use crate::cex_public_common::read;
use crate::lost::Env;

/// Первый записанный кадр стакана CAKE.
fn frame(v: &str) -> String {
    let (file, mark) = match v {
        "phemex" => ("phemex_ws_orderbook_sCAKEUSDT.jsonl", "\"type\":\"snapshot\""),
        _ => ("xt_ws_depth.jsonl", "\"depth@cake_usdt,20\""),
    };
    read(file).unwrap().lines().find(|l| l.contains(mark)).unwrap().to_string()
}

/// Локальный WebSocket: на подписку — подтверждение и кадр, дальше тишина. Возвращает адрес.
async fn ws(v: &'static str) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else { return };
                while let Some(Ok(m)) = ws.next().await {
                    let Message::Text(m) = m else { continue };
                    let Ok(x) = serde_json::from_str::<Value>(&m) else { continue };
                    if x["method"].as_str().is_some_and(|m| m.ends_with("subscribe")) {
                        let ack = match v {
                            "phemex" => json!({"error": null, "id": x["id"], "result": {"status": "success"}}),
                            _ => json!({"id": x["id"], "code": 0, "msg": "SUCCESS", "method": "subscribe"}),
                        };
                        let _ = ws.send(Message::Text(ack.to_string().into())).await;
                        let _ = ws.send(Message::Text(frame(v).into())).await;
                    }
                }
            });
        }
    });
    url
}

/// Адаптер со свежим стаканом CAKE в памяти.
pub async fn with_book(e: &Env, v: &'static str) -> Arc<dyn Venue> {
    let set = [
        ("venue.ws_url", json!(ws(v).await)),
        ("feed.stale_after_ms", json!(60000)),
        ("venue.book_stale_ms", json!(60000)),
        ("venue.book_stream", json!("depth")),
        ("venue.depth_levels", json!(20)),
        ("venue.fee_cache_s", json!(3600)),
        ("venue.ws_subs_per_sec", json!(10)),
        ("venue.ws_streams_per_msg", json!(10)),
        ("venue.ws_symbols_per_conn", json!(100)),
        ("venue.ws_ping_ms", json!(5000)),
        ("venue.ws_silence_ms", json!(60000)),
        ("venue.ws_reconnect_pause_ms", json!(60000)),
    ];
    for (k, x) in set {
        e.settings.set(k, Scope::Venue(v.into()), Some(x), "тест").await.unwrap();
    }
    let fee = json!([{"symbol": "sCAKEUSDT", "takerFeeRateEr": 100000, "makerFeeRateEr": 100000}]);
    e.srv.on("GET /api-data/spots/fee-rate", Some((200, json!({"code": 0, "msg": "", "data": {"symbolFeeRates": fee}}))));
    let x = venue(e, v);
    let coin = ask(v, Side::Sell).asset;
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    x.subscribe_market(vec![coin.clone()], tx).await.unwrap();
    for _ in 0..500 {
        if x.quote_snapshot(&coin, Side::Sell).await.is_ok() {
            return x;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let why = x.quote_snapshot(&coin, Side::Sell).await.err().map(|e| e.message);
    panic!("{v}: стакана нет: {why:?}");
}
