//! Файл: tests/exit_sale_common/mod.rs
//! Что делает: пере-замер продажи через исполнитель ЦЕЛИКОМ (exec/executor/remeasure.rs probe) на записи узла
//! tests/data/exit_sale_614. Узел-петля: первая симуляция — откат той же продажи с minOut = получено + 1, вторая — замер;
//! вызовы второй сверяются с записью дословно, лишний запрос — провал. Нативной монете чтения не нужны — один execute.
//! Записи Arbitrum и Base идут в окружении BSC: вызовы и расчёт налога от сети не зависят, числа выхода — в 18 знаках.
//! Кто вызывает: tests/{exit_native_609, exit_sale_614}.rs.
//! От чего зависит: arb::venues::bsc_dex::exec, tests/{exit_core_common, exit_replay_common}. Моков нет: ответы — запись.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy_primitives::{Address, U256};
use arb::core::types::Remeasure;
use arb::gateway::errors::GatewayError;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::executor::remeasure;
use arb::venues::bsc_dex::num::to_decimal;
use axum::{Json, Router, routing::post};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::buy_bound_common::{d, read};
use super::exit_core_common::sale;
use super::exit_replay_common::{Net, net};

/// Продажи записей BSC, Arbitrum и Base по порядку.
pub fn rows() -> Vec<Value> {
    let of = |net: &str| read(&format!("exit_sale_614/{net}.json"))["rows"].as_array().unwrap().clone();
    ["bsc", "arbitrum", "base"].into_iter().flat_map(of).collect()
}

async fn node(row: Value) -> String {
    let asked = Arc::new(AtomicUsize::new(0));
    let answer = move |Json(b): Json<Value>| {
        let result = match b["method"].as_str().unwrap() {
            "eth_chainId" => json!("0x38"),
            "eth_simulateV1" => {
                let calls = &b["params"][0]["blockStateCalls"][0]["calls"];
                let one = calls.as_array().unwrap().len() == 1;
                match asked.fetch_add(1, Ordering::SeqCst) {
                    0 if one => json!([{ "calls": [row["revert"]] }]),
                    1 if one => {
                        assert_eq!(calls[0], row["calls"][2]);
                        json!([{ "calls": [row["answer"][2]] }])
                    }
                    1 => {
                        assert_eq!(calls, &row["calls"], "вызовы бота не совпали с записью");
                        json!([{ "calls": row["answer"] }])
                    }
                    n => panic!("лишняя симуляция {n}: {calls}"),
                }
            }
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

/// Пере-замер продажи записи без разрешения повтора: выход модели на 5 % больше полученного. Принимает: запись, адрес
/// dex.native_wrapped, модельный налог. Возвращает: окружение (события, очереди) и отказ с числами замера.
pub async fn run(row: &Value, wrapped: Address, tax: Decimal) -> (Net, GatewayError) {
    let (n, out) = run_as(row, wrapped, tax, None).await;
    (n, out.unwrap_err())
}

/// То же с условиями повтора `floor` (от полученного). Возвращает: окружение и новый minOut вызова либо отказ.
pub async fn run_as(row: &Value, wrapped: Address, tax: Decimal, floor: Option<&dyn Fn(Decimal) -> Remeasure>) -> (Net, Result<Decimal, GatewayError>) {
    let n = net("bsc").await;
    let (mut call, wallet, _) = sale(row);
    let url = node(row.clone()).await;
    for (k, v) in [("bsc.node_http_url", url), ("dex.native_wrapped", format!("{wrapped:#x}"))] {
        let own = Scope::Venue("bsc_dex".into());
        n.env.ctx.settings.set(k, own, Some(json!(v)), "тест").await.unwrap();
    }
    let got: U256 = row["received"].as_str().unwrap().parse().unwrap();
    let mut r = n.req(None);
    r.asset.contract = Some(call.token_in);
    call.min_out = got + U256::ONE;
    r.remeasure = floor.map(|f| f(to_decimal(got, 18).unwrap()));
    // Цена согласия — за монету: ордер на одну.
    r.qty = Decimal::ONE;
    let exp = [(to_decimal(got, 18).unwrap() / d("0.95"), tax)];
    let (at, ctx) = ((141_187_461, 1_798_102_000), n.env.ctx.clone());
    let out = remeasure::probe(&ctx, &r, &mut call, wallet, at, (18, 18), "", &exp, &n.env).await;
    (n, out.map(|_| to_decimal(call.min_out, 18).unwrap()))
}
