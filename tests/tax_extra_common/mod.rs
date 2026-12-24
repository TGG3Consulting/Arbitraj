//! Файл: tests/tax_extra_common/mod.rs
//! Что делает: сцена тестов второго цикла налогов вселенной (решения 639, 641): площадка bsc_dex на локальном узле, который держит
//! ответ на время блока, голова сети и ожидание условия.
//! Кто вызывает: tests/{tax_extra_639, tax_extra_queue_639}.rs.
//! От чего зависит: tests/route_common (подключает вызывающий), axum, arb::venues::bsc_dex::{node, parts}.

use std::time::Duration;

use axum::{Json, Router, routing::post};
use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::watch;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::node::heads::Heads;
use arb::venues::bsc_dex::parts::Parts;

use crate::route_common::ctx;

/// Площадка на узле, который отвечает на время блока только после открытия ворот. Ошибок нет.
pub async fn held(more: &[(&str, Value)]) -> (Parts, watch::Sender<bool>) {
    let (go, gate) = watch::channel(false);
    let reply = move |Json(b): Json<Value>| {
        let mut gate = gate.clone();
        async move {
            let r = match b["method"].as_str().unwrap_or_default() {
                "eth_chainId" => json!("0x38"),
                "eth_getBlockByNumber" => {
                    gate.wait_for(|open| *open).await.unwrap();
                    json!({"hash": format!("{:#066x}", 1), "timestamp": format!("{:#x}", Utc::now().timestamp())})
                }
                m => return Json(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32601, "message": m}})),
            };
            Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": r}))
        }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    let p = Parts::new(ctx().await);
    for name in ["http.timeout_ms", "http.body_idle_ms", "http.total_ms", "http.max_body_bytes"] {
        p.ctx.settings.set(name, Scope::Global, Some(json!(60_000)), "тест").await.unwrap();
    }
    for name in ["tax.recheck_interval_s", "tax.retry_s"] {
        p.ctx.settings.set(name, Scope::Global, Some(json!(3600)), "тест").await.unwrap();
    }
    let base = [
        ("bsc.node_http_url", json!(url)),
        ("bsc.node_http_rps", json!(1000)),
        ("dex_dex.universe_rps", json!(1000)),
        ("feed.stale_after_ms", json!(600_000)),
        ("feed.max_block_age_ms", json!(600_000)),
        ("check.probe_parallel", json!(1)),
    ];
    for (n, v) in base.iter().chain(more) {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v.clone()), "тест").await.unwrap();
    }
    (p, go)
}

/// Голова 100, время известно только у блока 99: первый, кому нужно время, ждёт узел, остальные берут время 99.
pub fn head(h: &Heads) {
    let secs = Utc::now().timestamp() as u64;
    h.remember_time(99, BlockTime { secs, millis: secs * 1000 });
    h.observe(100);
}

pub async fn until(ok: impl Fn() -> bool) -> bool {
    for _ in 0..500 {
        if ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}
