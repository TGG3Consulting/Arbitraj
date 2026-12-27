//! Файл: tests/cycle_loan_gas_691.rs
//! Что проверяет: решение 691 — план круга DEX ↔ DEX (quote/cycle_cost.rs quote, им же считает Venue::dex_cycle_quote): в займе базу платит
//! заёмщик, поэтому газа разрешения базовой монеты исполнителю в затратах нет и разрешение у узла не спрашивается; у круга за свои деньги
//! оно по-прежнему в затратах, ровно один раз.
//!
//! Записано: пулы BSC (tests/data/routes_2026-10-29). Условное: цена газа узла 1 гвей, газ обмена 120 000 (route_common), газ разрешения
//! 46 000, выданного разрешения нет; кошелёк — ключ примера EIP-155.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, axum, arb::venues::bsc_dex::quote::{cycle, cycle_cost}.

mod route_common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::Address;
use axum::routing::post;
use axum::{Json, Router, extract::State};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use arb::core::types::{CycleQuote, PoolRef};
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::quote::cycle_cost::{self, Rates};
use arb::venues::bsc_dex::quote::{cycle, cycle_rank, cycle_rate};
use route_common::*;

const GWEI: u64 = 1_000_000_000;
const APPROVE: u64 = 46_000;

type Asked = Arc<Mutex<Vec<String>>>;

/// Узел: цена газа и пустое разрешение; помнит, что спросили.
async fn node(State(asked): State<Asked>, Json(q): Json<Value>) -> Json<Value> {
    let method = q["method"].as_str().unwrap_or("?").to_string();
    // Прочее не ждём: лишний запрос виден по списку спрошенного.
    let result = json!(if method == "eth_gasPrice" { format!("{GWEI:#x}") } else { format!("0x{:064x}", 0) });
    asked.lock().unwrap().push(method);
    Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": result}))
}

/// Рынок записи с кошельком, исполнителем и одним готовым каналом без чаевых. Возвращает: части и запросы к узлу.
async fn scene() -> (Parts, Asked) {
    let asked = Asked::default();
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(node)).with_state(asked.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let p = parts().await;
    let own = || Scope::Venue("bsc_dex".into());
    for (n, s, v) in [
        ("bsc.node_http_url", own(), json!(url)),
        ("bsc.node_http_rps", own(), json!(100_000)),
        ("feed.stale_after_ms", own(), json!(600_000)),
        ("feed.max_block_age_ms", own(), json!(600_000)),
        ("send.gas_price_markup_pct", own(), json!("0")),
        ("dex.gas_mode", own(), json!("legacy")),
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(5000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
    ] {
        p.ctx.settings.set(n, s, Some(v), "тест").await.unwrap_or_else(|e| panic!("{n}: {e:?}"));
    }
    let (pw, kdf) = (|| Zeroizing::new("local-fixture".to_string()), KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 });
    p.ctx.vault.create(pw(), kdf).await.unwrap();
    p.ctx.vault.change(pw(), "wallet.test.key", Some(Zeroizing::new("46".repeat(32))), kdf).await.unwrap();
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    channel(&p, "blockrazor", "single").await;
    let millis = chrono::Utc::now().timestamp_millis() as u64;
    p.heads.remember_time(1, BlockTime { secs: millis / 1000, millis });
    p.heads.observe(1);
    for e in p.registry.snapshot() {
        p.checks.update_pool(&e.pool.reference, |f| (f.gas_approve_buy, f.gas_approve_sell) = (Some(APPROVE), Some(APPROVE)));
    }
    (p, asked)
}

/// План круга USDT → CAKE → USDT на вход 10 USDT.
async fn plan(p: &Parts, loan: bool) -> CycleQuote {
    let q = p.quoting();
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let mut rates = cycle_rate::Rates::new(&g, p.registry.depth());
    let path = cycle_rank::top(&p.ctx, &g, &mut rates, USDT, 3, 50, None).paths.into_iter().next().expect("круг записи");
    let dec: HashMap<Address, u8> = [CAKE, USDT, BTCB, WBNB].into_iter().map(|t| (t, 18)).collect();
    let legs = cycle::legs_for_cycle(&q, &path, 18, &dec).expect("ноги круга");
    assert!(legs.iter().all(|l| matches!(l.entry.pool.reference, PoolRef::Contract(_))));
    let r = Rates { base_usdt: Decimal::ONE, bnb_usdt: Decimal::from(600), bnb_in_base: Decimal::from(600) };
    let c = cycle_cost::quote(&q, &legs, USDT, Decimal::TEN, (r, false, loan)).await.unwrap_or_else(|e| panic!("займ {loan}: {}", e.message));
    assert!(c.form.contains("исполнитель"), "{}", c.form);
    c
}

#[tokio::test]
async fn a_loan_pays_no_approval_gas() {
    let (p, asked) = scene().await;
    let loan = plan(&p, true).await;
    assert_eq!(*asked.lock().unwrap(), ["eth_gasPrice"], "займ разрешения не читает");
    let own = plan(&p, false).await;
    assert_eq!(*asked.lock().unwrap(), ["eth_gasPrice", "eth_call"]);
    let approve = Decimal::from(APPROVE) / Decimal::from(GWEI);
    assert_eq!(own.cost_bnb - loan.cost_bnb, approve, "{} и {}", own.cost_bnb, loan.cost_bnb);
    assert!(loan.cost_bnb > Decimal::ZERO, "газ обмена в займе остаётся");
    // Выход тот же, чистая прибыль займа больше ровно на это разрешение.
    assert_eq!((own.input, own.output), (loan.input, loan.output));
    assert_eq!(loan.net_base - own.net_base, own.cost_base - loan.cost_base);
}
