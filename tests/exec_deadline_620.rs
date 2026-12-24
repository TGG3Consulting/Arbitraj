//! Файл: tests/exec_deadline_620.rs
//! Что делает: решение 620 (К7) — вышедший срок у исполнителей v5–v7 (откат без текста) узнаётся по времени симулированного
//! блока. Запись tests/data/exec_deadline_620 (BSC и Ethereum, по два узла); узел-петля отдаёт записанный ответ, только если
//! вызов и время блока совпали с записью дословно:
//! 1. проба сделки (exec/executor/sim.rs run): «срок вышел» — StaleData с подсказкой, «минимум» — прежний откат, «в срок» —
//!    проходит; по одной симуляции на пробу;
//! 2. сухая сделка (exec/dry_judge.rs): к вышедшему сроку — подсказка, к минимуму — нет;
//! 3. пробы пулов (check/sim_base.rs head_in_time): dex.deadline_s меньше шага сети — «не проверено», без симуляции.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{exec, check}. Моков нет: ответы — запись.

mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy_primitives::{Address, U256};
use axum::{Json, Router, routing::post};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::sim_base::{self, Base};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::ctx::{Ctx, Place};
use arb::venues::bsc_dex::exec::dry_build::{Built, Ready};
use arb::venues::bsc_dex::exec::dry_judge;
use arb::venues::bsc_dex::exec::dry_sim::Sim;
use arb::venues::bsc_dex::exec::executor::call::ExecCall;
use arb::venues::bsc_dex::exec::executor::dry::ExecTx;
use arb::venues::bsc_dex::exec::executor::sim;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::node::heads::Heads;

/// Запись сети и окружение площадки, узел которого — петля с ответами узла записи `node`. Возвращает: запись, окружение,
/// счёт симуляций. Ошибок нет (паника теста).
async fn net(name: &str, node: usize) -> (Value, Ctx, Arc<AtomicUsize>) {
    let text = std::fs::read_to_string(format!("tests/data/exec_deadline_620/{name}.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let (rec, seen) = (v.clone(), asked.clone());
    let answer = move |Json(b): Json<Value>| {
        let result = match b["method"].as_str().unwrap() {
            "eth_chainId" => json!(format!("{:#x}", rec["chain"].as_u64().unwrap())),
            "eth_simulateV1" => {
                seen.fetch_add(1, Ordering::SeqCst);
                let block = &b["params"][0]["blockStateCalls"][0];
                let time = rec["head_time"].as_u64().unwrap() + rec["step"].as_u64().unwrap();
                assert_eq!(block["blockOverrides"]["time"], json!(format!("{time:#x}")));
                let all = rec["cases"].as_object().unwrap();
                let c = all.values().find(|c| c["call"] == block["calls"][0]);
                json!([{ "calls": [c.expect("вызов не из записи")["answers"][node]] }])
            }
            m => panic!("запрос, которого в пробе нет: {m}"),
        };
        async move { Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": result})) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(answer));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let mut ctx = route_common::ctx().await;
    let (id, chain) = if name == "bsc" { ("bsc_dex", "bsc") } else { ("eth_dex", "ethereum") };
    ctx.place = Place { id, all: &["bsc_dex", "eth_dex"] };
    let own = Scope::Venue(id.into());
    for (k, scope, val) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("dex.chain", own.clone(), json!(chain)),
        ("dex.evm_chain_id", own.clone(), v["chain"].clone()),
        ("dex.block_interval_ms", own.clone(), json!(v["step"].as_u64().unwrap() * 1000)),
        ("feed.stale_after_ms", own.clone(), json!(60_000)),
        ("bsc.node_http_rps", own.clone(), json!(100)),
        ("bsc.node_http_url", own, json!(url)),
    ] {
        ctx.settings.set(k, scope, Some(val), "тест").await.unwrap();
    }
    (v, ctx, asked)
}

/// Вызов исполнителя случая записи (без шагов, вход 0). Ошибок нет.
fn call(v: &Value, name: &str, tokens: (Address, Address)) -> ExecCall {
    let c = &v["cases"][name];
    ExecCall {
        executor: c["call"]["to"].as_str().unwrap().parse().unwrap(),
        token_in: tokens.0,
        amount_in: U256::ZERO,
        token_out: tokens.1,
        min_out: U256::from(u8::from(name == "минимум")),
        deadline: U256::from(c["deadline"].as_u64().unwrap()),
        steps: vec![],
        first_step_llamma: false,
        native: None,
        gated: vec![],
    }
}

/// Токены вызова из данных записи: tokenIn — первое слово, tokenOut — третье. Ошибок нет.
fn tokens(v: &Value) -> (Address, Address) {
    let data = v["cases"]["в срок"]["call"]["input"].as_str().unwrap();
    let word = |i: usize| data[10 + 64 * i + 24..10 + 64 * (i + 1)].parse().unwrap();
    (word(0), word(2))
}

#[tokio::test]
async fn a_passed_deadline_without_text_is_told_by_the_simulated_block_time() {
    for (name, node) in [("bsc", 0), ("bsc", 1), ("ethereum", 0), ("ethereum", 1)] {
        let (v, ctx, asked) = net(name, node).await;
        let owner: Address = v["cases"]["в срок"]["call"]["from"].as_str().unwrap().parse().unwrap();
        let at = (v["block"].as_u64().unwrap(), v["head_time"].as_u64().unwrap());
        let t = tokens(&v);
        let ok = sim::run(&ctx, &call(&v, "в срок", t), owner, at).await.unwrap();
        assert!(ok.ok(), "{name}: в срок — проходит");
        let e = sim::run(&ctx, &call(&v, "срок вышел", t), owner, at).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::StaleData, "{name}: {}", e.message);
        assert!(e.message.contains("dex.deadline_s"), "{name}: {}", e.message);
        let low = sim::run(&ctx, &call(&v, "минимум", t), owner, at).await.unwrap();
        assert_eq!(sim::received(&ctx, &low).unwrap_err().code, ErrorCode::NoRoute, "{name}");
        assert_eq!(asked.load(Ordering::SeqCst), 3, "{name}: по одной симуляции на пробу");
        // Сухая сделка: тот же ответ узла, тот же срок.
        for (case, late) in [("срок вышел", true), ("минимум", false)] {
            let answer = v["cases"][case]["answers"][node].clone();
            let res: Vec<CallResult> = vec![serde_json::from_value(answer).unwrap()];
            let tx = ExecTx { call: call(&v, case, t), approvals: vec![], over: vec![], form: String::new() };
            let ready = Ready {
                built: Built::Exec(tx),
                legs: vec![],
                coins: Decimal::ZERO,
                usdt: Decimal::ZERO,
                form: String::new(),
                by_quoter: None,
                at: Base::timed(at.0, at.1, v["step"].as_u64().unwrap()),
            };
            let mut sim = Sim::default();
            dry_judge::judge(&ready, &res, &[(0, false)], None, &mut sim);
            let why = sim.reason.unwrap();
            assert_eq!(why.contains("dex.deadline_s"), late, "{name} {case}: {why}");
        }
    }
}

#[tokio::test]
async fn pool_probes_do_not_judge_when_the_deadline_is_shorter_than_a_block() {
    let (v, ctx, asked) = net("ethereum", 0).await;
    // Узел теста — петля, а у своего узла бот требует порог возраста головы; значит, голова — свежая, а не из записи.
    let own = Scope::Venue("eth_dex".into());
    ctx.settings.set("feed.max_block_age_ms", own, Some(json!(60_000)), "тест").await.unwrap();
    let number = v["block"].as_u64().unwrap();
    let secs = chrono::Utc::now().timestamp() as u64;
    let heads = Heads::default();
    heads.observe(number);
    heads.remember_time(number, BlockTime { secs, millis: secs * 1000 });
    // 6 с — совет для Base; 12 с — ровно шаг Ethereum (правило контракта — «не позже срока»); 24 с — совет для Ethereum.
    for (limit, ok) in [(6, false), (11, false), (12, true), (24, true)] {
        let own = Scope::Venue("eth_dex".into());
        ctx.settings.set("dex.deadline_s", own, Some(json!(limit)), "тест").await.unwrap();
        match sim_base::head_in_time(&ctx, &heads).await {
            Ok(got) => assert!(ok && got == (Base::timed(number, secs, 12), secs), "{limit}: {got:?}"),
            Err(e) => {
                assert!(!ok, "{limit}: {}", e.message);
                assert_eq!(e.code, ErrorCode::NoRoute);
                assert!(e.message.contains("dex.deadline_s = "), "{}", e.message);
            }
        }
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0, "симуляций не было");
}
