//! Файл: tests/bsc_dex_chain_check_retry.rs
//! Что делает: аудит settle-node п. 1 — сверка сети перед подпиской на рынок (node/chain_id.rs check_start) у площадки
//! с профилем сети (base_dex). Узел на адресе-петле (как tests/registered_module_admission.rs): первые ответы — HTTP 503
//! (сбой связи: Unreachable, failover::switchable), дальше — eth_chainId. Проверяется: при сбое связи сверка не
//! обрывает подписку, а повторяется через dex.verify_retry_s и проходит, когда узел ответил своей сетью; узел другой
//! сети — отказ без повтора; dex.verify_retry_s не задана — прежний отказ с причиной. chainId — значения протоколов
//! (Base 8453 = 0x2105, BSC 56 = 0x38). Сеть наружу не нужна.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{node::chain_id, ctx}, tests/route_common (окружение на настоящей SQLite).

mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::node::chain_id;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

/// Узел-петля: первые `fail` запросов — HTTP 503, дальше — eth_chainId = `chain`. Возвращает адрес и счётчик запросов.
async fn node(fail: usize, chain: &'static str) -> (String, Arc<AtomicUsize>) {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    let respond = move |Json(body): Json<Value>| {
        let seen = seen.clone();
        async move {
            if seen.fetch_add(1, Ordering::SeqCst) < fail {
                return (StatusCode::SERVICE_UNAVAILABLE, "").into_response();
            }
            Json(json!({"jsonrpc":"2.0","id":body["id"],"result":chain})).into_response()
        }
    };
    let app = Router::new().route("/", post(respond));
    tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });
    (url, hits)
}

/// Окружение площадки base_dex с узлом `url`; `retry` — dex.verify_retry_s (None — не задана).
async fn base_ctx(url: &str, retry: Option<u64>) -> Ctx {
    let mut ctx = route_common::ctx().await;
    ctx.place = arb::venues::bsc_dex::ctx::Place {
        id: "base_dex",
        all: &["bsc_dex", "base_dex"],
    };
    let v = Scope::Venue("base_dex".into());
    let mut rows = vec![
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("dex.chain", v.clone(), json!("base")),
        ("dex.evm_chain_id", v.clone(), json!(8453)),
        ("bsc.node_http_rps", v.clone(), json!(100)),
        ("bsc.node_http_url", v.clone(), json!(url)),
    ];
    if let Some(s) = retry {
        rows.push(("dex.verify_retry_s", v.clone(), json!(s)));
    }
    for (k, scope, val) in rows {
        ctx.settings.set(k, scope, Some(val), "тест").await.unwrap();
    }
    ctx
}

#[tokio::test]
async fn link_failure_waits_and_retries_until_node_answers() {
    let (url, hits) = node(2, "0x2105").await;
    let ctx = base_ctx(&url, Some(1)).await;
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        chain_id::check_start(&ctx),
    )
    .await
    .expect("сверка не закончилась");
    assert!(r.is_ok(), "{r:?}");
    assert!(hits.load(Ordering::SeqCst) >= 3, "были повторы после 503");
}

#[tokio::test]
async fn wrong_chain_is_refused_without_retry() {
    let (url, _) = node(0, "0x38").await;
    let ctx = base_ctx(&url, Some(1)).await;
    let e = chain_id::check_start(&ctx).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::BadResponse, "{}", e.message);
}

#[tokio::test]
async fn link_failure_without_retry_setting_is_refused() {
    let (url, _) = node(usize::MAX, "0x2105").await;
    let ctx = base_ctx(&url, None).await;
    let e = chain_id::check_start(&ctx).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Unreachable, "{}", e.message);
    assert!(e.message.contains("dex.verify_retry_s"), "{}", e.message);
}

/// Аудит settle-node п. 11, 12: подтверждение сети точки держится при сохранении посторонней настройки (раньше каждое
/// изменение любой настройки снимало его); параллельные запросы к неподтверждённой точке ждут одну сверку
/// (single-flight); сбой связи (HTTP 503) подтверждение не снимает. Узел-петля считает eth_chainId.
#[tokio::test]
async fn confirmation_is_single_flight_and_survives_unrelated_settings() {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let chain_ids = Arc::new(AtomicUsize::new(0));
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (seen, down) = (chain_ids.clone(), fail.clone());
    let respond = move |Json(body): Json<Value>| {
        let (seen, down) = (seen.clone(), down.clone());
        async move {
            if body["method"] == "eth_chainId" {
                seen.fetch_add(1, Ordering::SeqCst);
                return Json(json!({"jsonrpc":"2.0","id":body["id"],"result":"0x2105"}))
                    .into_response();
            }
            if down.load(Ordering::SeqCst) {
                return (StatusCode::SERVICE_UNAVAILABLE, "").into_response();
            }
            Json(json!({"jsonrpc":"2.0","id":body["id"],"result":"0x10"})).into_response()
        }
    };
    let app = Router::new().route("/", post(respond));
    tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });
    let ctx = base_ctx(&url, Some(1)).await;
    let calls = (0..5).map(|_| {
        arb::venues::bsc_dex::node::rpc::call::<alloy_primitives::U64>(
            &ctx,
            "eth_blockNumber",
            json!([]),
        )
    });
    for r in futures_util::future::join_all(calls).await {
        assert!(r.is_ok(), "{r:?}");
    }
    assert_eq!(
        chain_ids.load(Ordering::SeqCst),
        1,
        "одна сверка на параллельные запросы"
    );
    // Посторонняя настройка — подтверждение держится.
    ctx.settings
        .set(
            "dex.verify_retry_s",
            Scope::Venue("base_dex".into()),
            Some(json!(2)),
            "тест",
        )
        .await
        .unwrap();
    fail.store(true, Ordering::SeqCst);
    let e = arb::venues::bsc_dex::node::rpc::call::<alloy_primitives::U64>(
        &ctx,
        "eth_blockNumber",
        json!([]),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::Unreachable, "{}", e.message);
    fail.store(false, Ordering::SeqCst);
    arb::venues::bsc_dex::node::rpc::call::<alloy_primitives::U64>(
        &ctx,
        "eth_blockNumber",
        json!([]),
    )
    .await
    .unwrap();
    assert_eq!(
        chain_ids.load(Ordering::SeqCst),
        1,
        "сбой связи и смена настройки не снимают подтверждение"
    );
}
