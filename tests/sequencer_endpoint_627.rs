//! Файл: tests/sequencer_endpoint_627.rs
//! Что делает: решение 627 — отправка на официальные адреса секвенсоров Base и Arbitrum, которые метода eth_chainId не знают.
//! Ответы на eth_chainId — как сняты 24.12.2026 (Base — HTTP 403 с −32601, Arbitrum — HTTP 200 с −32601). Проверяет: такой
//! адрес спрашивается один раз и принимает транзакцию; 403 без кода, другой chainId и отказ самой отправки — ошибка;
//! открытому каналу Ethereum «метода нет» по-прежнему не годится.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, axum. Настройки: числа сцены.

mod private_buy_common;

use std::sync::{Arc, Mutex};

use alloy_primitives::{Bytes, hex, keccak256};
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use serde_json::{Value, json};

use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::send::channel::Channel;
use arb::venues::bsc_dex::send::sequencer_cond::Terms;
use arb::venues::bsc_dex::send::{public, ready, sequencer};
use private_buy_common::{ETH, Net, channel_on, scene, set};

const BASE: Net =
    Net { place: "base_dex", all: &["base_dex"], chain_id: 8453, chain: "base", gas_mode: "op_stack_eip1559", ticker: "ETH" };
const ARB: Net =
    Net { place: "arb_dex", all: &["arb_dex"], chain_id: 42161, chain: "arbitrum", gas_mode: "eip1559_l1", ticker: "ETH" };
const NO_METHOD: &str = r#"{"jsonrpc":"2.0","error":{"code":-32601,"message":"rpc method is not allowed"},"id":1}"#;

/// Адрес отправки: ответ на eth_chainId, принимает ли транзакции, какие методы спросили.
struct Point {
    chain: (u16, String),
    takes: bool,
    seen: Mutex<Vec<String>>,
}

async fn serve(State(p): State<Arc<Point>>, Json(q): Json<Value>) -> (StatusCode, String) {
    let method = q["method"].as_str().unwrap().to_string();
    p.seen.lock().unwrap().push(method.clone());
    if method == "eth_chainId" {
        return (StatusCode::from_u16(p.chain.0).unwrap(), p.chain.1.clone());
    }
    if !p.takes {
        return (StatusCode::FORBIDDEN, NO_METHOD.into());
    }
    let hash = keccak256(hex::decode(q["params"][0].as_str().unwrap()).unwrap());
    (StatusCode::OK, json!({"jsonrpc": "2.0", "id": q["id"], "result": hash}).to_string())
}

/// Две отправки подряд в канал `ch` с адресом, который так отвечает. Возвращает: итог второй (или первой ошибки) и методы.
async fn twice(ctx: &Ctx, ch: &'static Channel, chain: (u16, &str), takes: bool) -> (GatewayResult<()>, Vec<String>) {
    let point = Arc::new(Point { chain: (chain.0, chain.1.into()), takes, seen: Mutex::default() });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(serve)).with_state(point.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    set(ctx, "channel.url", Scope::Channel(ch.id.into()), json!(url)).await;
    let r = ready::prepare(ctx, ch).unwrap_or_else(|s| panic!("канал не готов: {s:?}"));
    let raw = [Bytes::from(vec![2, 1])];
    let mut out = Ok(());
    for _ in 0..2 {
        // Время головы нужно только условной отправке секвенсора Arbitrum (channel.cond_time_window_s).
        let terms = Terms { head_time: Some(1_766_570_000), known: None };
        out = r.send(ctx, &raw, 0, terms, &mut None).await;
        if out.is_err() {
            break;
        }
    }
    let seen = point.seen.lock().unwrap().clone();
    (out, seen)
}

#[tokio::test]
async fn sequencer_without_chain_id_takes_transactions() {
    let (_, url, env, _) = scene(BASE, "sequencer").await;
    channel_on(&env.ctx, &url, "base_public", "single", Some("base")).await;
    for status in [403, 200] {
        let (out, seen) = twice(&env.ctx, &public::BASE, (status, NO_METHOD), true).await;
        out.unwrap_or_else(|e| panic!("HTTP {status}: {}", e.message));
        assert_eq!(seen, ["eth_chainId", "eth_sendRawTransaction", "eth_sendRawTransaction"], "HTTP {status}");
    }
    // Обычный узел Base с eth_chainId — как раньше.
    let (out, seen) = twice(&env.ctx, &public::BASE, (200, r#"{"jsonrpc":"2.0","id":1,"result":"0x2105"}"#), true).await;
    out.unwrap();
    assert_eq!(seen.len(), 3);
}

#[tokio::test]
async fn any_other_answer_still_stops_sending() {
    let (_, url, env, _) = scene(BASE, "sequencer-refuse").await;
    channel_on(&env.ctx, &url, "base_public", "single", Some("base")).await;
    for (answer, code) in [
        ((403, "<html>Forbidden</html>"), ErrorCode::InvalidCredentials),
        ((200, r#"{"jsonrpc":"2.0","id":1,"result":"0x1"}"#), ErrorCode::BadResponse),
        ((200, r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32600,"message":"invalid request"}}"#), ErrorCode::BadResponse),
        ((503, ""), ErrorCode::Unreachable),
    ] {
        let (out, seen) = twice(&env.ctx, &public::BASE, answer, true).await;
        assert_eq!(out.unwrap_err().code, code, "{answer:?}");
        assert_eq!(seen, ["eth_chainId"], "транзакция ушла: {answer:?}");
    }
    // «Метода нет» в ответ на саму отправку — отказ канала, а не «сеть не названа».
    let (out, seen) = twice(&env.ctx, &public::BASE, (403, NO_METHOD), false).await;
    assert!(out.is_err());
    assert_eq!(seen, ["eth_chainId", "eth_sendRawTransaction"]);
}

#[tokio::test]
async fn ethereum_channel_still_needs_chain_id() {
    let (_, url, env, _) = scene(ETH, "sequencer-eth").await;
    channel_on(&env.ctx, &url, "ethereum_public", "single", Some("ethereum")).await;
    let (out, seen) = twice(&env.ctx, &public::ETHEREUM, (200, NO_METHOD), true).await;
    assert!(out.is_err());
    assert_eq!(seen, ["eth_chainId"]);
}

/// Канал секвенсора Arbitrum: обычная и условная отправка; чужая сеть — отказ.
#[tokio::test]
async fn arbitrum_sequencer_takes_plain_and_conditional_transactions() {
    let (_, url, env, _) = scene(ARB, "sequencer-arb").await;
    let c = &env.ctx;
    channel_on(c, &url, "sequencer", "single", Some("arbitrum")).await;
    let own = || Scope::Channel("sequencer".into());
    set(c, "channel.http_timeout_ms", own(), json!(5000)).await;
    set(c, "dex.arb_gas_info", Scope::Venue("arb_dex".into()), json!("0x000000000000000000000000000000000000006C")).await;
    // Минимум цены газа канала читается с узла вместе с ценой газа.
    env.gas.fees(c, &env.heads).await.unwrap_or_else(|e| panic!("цена газа: {}", e.message));

    let (out, seen) = twice(c, &sequencer::CHANNEL, (200, NO_METHOD), true).await;
    out.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(seen, ["eth_chainId", "eth_sendRawTransaction", "eth_sendRawTransaction"]);

    set(c, "channel.cond_time_window_s", own(), json!(5)).await;
    let (out, seen) = twice(c, &sequencer::CHANNEL, (200, NO_METHOD), true).await;
    out.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(seen, ["eth_chainId", "eth_sendRawTransactionConditional", "eth_sendRawTransactionConditional"]);

    let (out, seen) = twice(c, &sequencer::CHANNEL, (200, r#"{"jsonrpc":"2.0","id":1,"result":"0x1"}"#), true).await;
    assert_eq!(out.unwrap_err().code, ErrorCode::BadResponse);
    assert_eq!(seen, ["eth_chainId"]);
}
