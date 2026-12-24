//! Файл: tests/exit_native_609.rs
//! Что делает: решение 609 (М12) у исполнителя: проба целиком на записях узла (tests/data/exit_min_607, exit_tax_609) — нативная
//! монета после отката продажи в перепроверку налогов не ставится, замер для решения 526 остаётся.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::exec, tests/{exit_replay_common, exit_core_common}. Моков нет.

mod buy_bound_common;
mod exit_core_common;
mod exit_replay_common;
mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy_primitives::{Address, U256};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::remeasure;
use arb::venues::bsc_dex::num::to_decimal;
use axum::{Json, Router, routing::post};
use buy_bound_common::{d, read};
use exit_core_common::sale;
use exit_replay_common::net;
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Узел-петля: первая проба — записанный пустой откат v6 по минимуму, вторая (minOut 1) — записанная продажа.
async fn node(revert: Value, sale: Value) -> String {
    let asked = Arc::new(AtomicUsize::new(0));
    let answer = move |Json(b): Json<Value>| {
        let result = match b["method"].as_str().unwrap() {
            "eth_chainId" => json!("0x38"),
            "eth_simulateV1" => match asked.fetch_add(1, Ordering::SeqCst) {
                0 => json!([{ "calls": [revert] }]),
                _ => json!([{ "calls": [sale] }]),
            },
            m => panic!("запрос, которого в пробе нет: {m}"),
        };
        async move { Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": result})) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(answer));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    url
}

/// М12: у исполнителя нативная монета (адрес = dex.native_wrapped) после отката и замера — ни в перепроверку, ни ядру на
/// закрытие; та же запись при другой обёртке — обычная монета, как раньше. Замер у обеих есть: его читает решение 526.
#[tokio::test]
async fn the_executor_does_not_recheck_the_native_coin() {
    let find = |file: &str, name: &str| -> Value {
        let v = read(file);
        let mut rows = v["rows"].as_array().unwrap().iter();
        rows.find(|r| r["case"].as_str().unwrap().starts_with(name)).unwrap().clone()
    };
    let revert = find("exit_min_607/revert.json", "исполнитель v6")["simulate"].clone();
    let row = find("exit_tax_609/sales.json", "исполнитель v6, вид 19");
    let got: U256 = row["received"].as_str().unwrap().parse().unwrap();
    let model = to_decimal(got, 18).unwrap() / d("0.95");
    for native in [true, false] {
        let mut n = net("bsc").await;
        let (mut call, wallet, _) = sale(&row);
        let coin = call.token_in;
        let own = Scope::Venue("bsc_dex".into());
        let url = node(revert.clone(), row["answer"][0].clone()).await;
        let wrapped = if native { coin } else { Address::repeat_byte(9) };
        for (k, v) in [("bsc.node_http_url", url), ("dex.native_wrapped", format!("{wrapped:#x}"))] {
            n.env.ctx.settings.set(k, own.clone(), Some(json!(v)), "тест").await.unwrap();
        }
        let mut r = n.req(None);
        r.asset.contract = Some(coin);
        call.min_out = got + U256::ONE;
        let (at, exp) = ((141_087_377, 1_798_057_000), [(model, Decimal::ZERO)]);
        let ctx = n.env.ctx.clone();
        let out = remeasure::probe(&ctx, &r, &mut call, wallet, at, (18, 18), "", &exp, &n.env).await;
        let e = out.unwrap_err();
        assert!(e.message.contains("пере-замер: модель"), "{}", e.message);
        assert!(e.message.contains("[проба 526:"), "{}", e.message);
        let w = n.env.wake.clone();
        for q in [&w.taxes, &w.hooks, &w.quoter, &w.pass] {
            assert_eq!(q.take().0.is_empty(), native, "{native}");
        }
        assert_eq!(n.gap().is_none(), native, "{native}");
    }
}
