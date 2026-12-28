//! Файл: tests/band_688_common/feed.rs
//! Что делает: свежий стакан в памяти настоящих адаптеров Phemex, XT, Bitget и KuCoin — локальный WebSocket отдаёт ЗАПИСАННЫЙ кадр CAKE после
//! подписки (tests/data/cex_public_2026-12-24, у KuCoin — cex_samples_2026_11_04). Ставки комиссии составлены по документации. У CoinEx записи потока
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
        "bitget" => ("bitget_ws_books15.jsonl", "\"action\":\"snapshot\""),
        // Кадр KuCoin 04.11.2026 лежит в записи текстом поля msg.
        "kucoin" => {
            let text = read("tests/data/cex_samples_2026_11_04/kucoin_ws.jsonl").unwrap();
            let all = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).unwrap()["msg"].as_str().map(str::to_string));
            return all.into_iter().find(|m| m.contains("\"topic\":\"/spotMarket/level2Depth50:CAKE-USDT\"")).unwrap();
        }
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
                if v == "kucoin" {
                    let _ = ws.send(Message::Text(json!({"id": "w", "type": "welcome"}).to_string().into())).await;
                }
                while let Some(Ok(m)) = ws.next().await {
                    let Message::Text(m) = m else { continue };
                    let Ok(x) = serde_json::from_str::<Value>(&m) else { continue };
                    if [&x["method"], &x["type"], &x["op"]].iter().any(|m| m.as_str().is_some_and(|m| m.ends_with("subscribe"))) {
                        let ack = match v {
                            "kucoin" => json!({"id": x["id"], "type": "ack"}),
                            "bitget" => json!({"event": "subscribe", "arg": x["args"][0]}),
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
    let url = ws(v).await;
    if v == "kucoin" {
        let mut bullet = super::recorded("tests/data/cex_samples_2026_11_04/kucoin_bullet_public.json");
        bullet["data"]["instanceServers"][0]["endpoint"] = json!(url);
        e.srv.on("POST /api/v1/bullet-public", Some((200, bullet)));
        let fee = json!([{"symbol": "CAKE-USDT", "takerFeeRate": "0.001", "makerFeeRate": "0.001"}]);
        e.srv.on("GET /api/v1/trade-fees", Some((200, json!({"code": "200000", "data": fee}))));
    }
    // Сколько уровней: у Bitget записан канал books15, у KuCoin — level2Depth50.
    let levels = match v {
        "bitget" => 15,
        "kucoin" => 50,
        _ => 20,
    };
    let set = [
        ("venue.ws_max_conns", json!(5)),
        ("venue.ws_url", json!(url)),
        ("venue.fee_requests_per_sec", json!(10)),
        ("feed.stale_after_ms", json!(60000)),
        ("venue.book_stale_ms", json!(60000)),
        ("venue.book_stream", json!("depth")),
        ("venue.depth_levels", json!(levels)),
        ("venue.fee_cache_s", json!(3600)),
        ("venue.ws_subs_per_sec", json!(10)),
        ("venue.ws_streams_per_msg", json!(10)),
        ("venue.ws_symbols_per_conn", json!(10)),
        ("venue.ws_ping_ms", json!(5000)),
        ("venue.ws_silence_ms", json!(60000)),
        ("venue.ws_reconnect_pause_ms", json!(60000)),
    ];
    for (k, x) in set {
        e.settings.set(k, Scope::Venue(v.into()), Some(x), "тест").await.unwrap();
    }
    let fee = json!([{"symbol": "sCAKEUSDT", "takerFeeRateEr": 100000, "makerFeeRateEr": 100000}]);
    e.srv.on("GET /api-data/spots/fee-rate", Some((200, json!({"code": 0, "msg": "", "data": {"symbolFeeRates": fee}}))));
    let fee = json!([{"symbol": "CAKEUSDT", "takerFeeRate": "0.002", "makerFeeRate": "0.002"}]);
    e.srv.on("GET /api/v2/common/all-trade-rate?", Some((200, json!({"code": "00000", "msg": "success", "data": fee}))));
    let x = venue(e, v);
    let coin = ask(v, Side::Sell).asset;
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    x.subscribe_market(vec![arb::core::types::Pair::for_test(&coin, arb::core::types::Cash::Base)], vec![], tx).await.unwrap();
    for _ in 0..500 {
        if x.quote_snapshot(&arb::core::types::Pair::for_test(&coin, arb::core::types::Cash::Base), Side::Sell).await.is_ok() {
            return x;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let why = x.quote_snapshot(&arb::core::types::Pair::for_test(&coin, arb::core::types::Cash::Base), Side::Sell).await.err().map(|e| e.message);
    panic!("{v}: стакана нет: {why:?}");
}
