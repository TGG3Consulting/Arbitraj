//! Файл: tests/bsc_dex_error_venue.rs
//! Что делает: аудит settle-node п. 6 и 7 — ошибки узла площадки base_dex приходят с площадкой base_dex (ctx.tag), а не
//! bsc_dex, и с сетью площадки в подписи источника («узел base (HTTP)» вместо «узел BSC (HTTP)»); у bsc_dex текст
//! прежний. Узел на адресе-петле (как tests/registered_module_admission.rs): eth_chainId — 0x2105 (Base 8453, значение
//! протокола), eth_call — пустой ответ «0x» (decimals() не по ABI → BadResponse разбора, node/call.rs decode).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{node::{call, abi}, ctx}, tests/route_common.

mod route_common;

use alloy_primitives::Address;
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::node::abi::IERC20;
use arb::venues::bsc_dex::node::call;
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

/// Узел-петля: eth_chainId — Base, остальное — «0x».
async fn node() -> String {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let respond = |Json(body): Json<Value>| async move {
        let result = if body["method"] == "eth_chainId" {
            json!("0x2105")
        } else {
            json!("0x")
        };
        Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result}))
    };
    let app = Router::new().route("/", post(respond));
    tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });
    url
}

#[tokio::test]
async fn base_dex_node_errors_carry_own_venue_and_network() {
    let url = node().await;
    let mut ctx = route_common::ctx().await;
    ctx.place = Place {
        id: "base_dex",
        all: &["bsc_dex", "base_dex"],
    };
    let v = Scope::Venue("base_dex".into());
    for (k, scope, val) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("dex.chain", v.clone(), json!("base")),
        ("dex.evm_chain_id", v.clone(), json!(8453)),
        ("bsc.node_http_rps", v.clone(), json!(100)),
        ("bsc.node_http_url", v, json!(url)),
    ] {
        ctx.settings.set(k, scope, Some(val), "тест").await.unwrap();
    }
    let e = call::view(
        &ctx,
        Address::repeat_byte(1),
        &IERC20::decimalsCall {},
        "latest",
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadResponse, "{}", e.message);
    assert_eq!(e.venue.as_ref().map(|v| v.0.as_str()), Some("base_dex"));
    assert!(e.message.contains("узел base (HTTP)"), "{}", e.message);
    assert!(!e.message.contains("узел BSC"), "{}", e.message);
    // У bsc_dex подпись прежняя.
    ctx.place = Place::BSC;
    let t = ctx.err(ErrorCode::Timeout, "узел BSC (HTTP): нет ответа");
    assert_eq!(t.venue.as_ref().map(|v| v.0.as_str()), Some("bsc_dex"));
    assert_eq!(t.message, "узел BSC (HTTP): нет ответа");
}
