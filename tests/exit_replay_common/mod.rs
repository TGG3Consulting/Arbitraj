//! Файл: tests/exit_replay_common/mod.rs
//! Что делает: узел-петля с записью tests/data/revert_data_608 (решения 607–609) и окружение пробы продажи. Петля отдаёт
//! записанный ответ, только если вызовы бота совпали с записанными дословно, и считает симуляции: лишний или другой
//! запрос — провал теста.
//! Кто вызывает: tests/{exit_replay_608, exit_tax_review_609, exit_native_609, exit_sale_614, exit_route_614}.rs.
//! От чего зависит: arb::venues::bsc_dex::exec, tests/{route_common, buy_bound_common}. Моков нет: ответы — запись.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use arb::core::types::{ExitGap, Remeasure, Side, TradeRequest};
use arb::gateway::core_out_must::MustOut;
use arb::gateway::errors::GatewayError;
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::sim_base::Base;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::exec::native::Wrap;
use arb::venues::bsc_dex::exec::plan::Plan;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::exec::ur::{IUniversalRouter, WRAP_ETH};
use arb::venues::bsc_dex::exec::ur_remeasure;
use arb::venues::bsc_dex::num::to_decimal;
use arb::venues::bsc_dex::pools::registry::Entry;
use axum::{Json, Router, routing::post};
use super::buy_bound_common::{bounded, d, read, req};
use super::route_common;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc::{Receiver, channel};

pub struct Net {
    pub v: Value,
    pub env: Env,
    pools: Vec<Entry>,
    events: Receiver<MarketEvent>,
    pub asked: Arc<AtomicUsize>,
    /// Случай записи, который проверяется: у двух откатов Permit2 вызов один и тот же, отличается состояние кошелька.
    now: Arc<Mutex<String>>,
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

pub fn case<'a>(v: &'a Value, name: &str) -> &'a Value {
    let mut all = v["cases"].as_array().unwrap().iter();
    all.find(|c| c["case"] == name).unwrap()
}

pub async fn net(name: &str) -> Net {
    let v = read(&format!("revert_data_608/{name}.json"));
    let asked = Arc::new(AtomicUsize::new(0));
    let now = Arc::new(Mutex::new(String::new()));
    let (record, seen, name_now) = (v.clone(), asked.clone(), now.clone());
    let answer = move |Json(b): Json<Value>| {
        let result = match b["method"].as_str().unwrap() {
            "eth_chainId" => json!(format!("{:#x}", record["chain_id"].as_u64().unwrap())),
            // Баланс выходного токена до пробы: у условного кошелька — 0 (первый balanceOf записи замера).
            "eth_call" => case(&record, "замер")["answer"][0]["returnData"].clone(),
            "eth_simulateV1" => {
                seen.fetch_add(1, Ordering::SeqCst);
                let calls = &b["params"][0]["blockStateCalls"][0]["calls"];
                let c = case(&record, &name_now.lock().unwrap());
                assert_eq!(&c["calls"], calls, "вызов бота не совпал с записью");
                json!([{ "calls": c["answer"] }])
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
    let (coin, usd) = (addr(&v["coin"]), addr(&v["usd"]));
    let (kind, pool) = (v["pool"][0].as_str().unwrap(), addr(&v["pool"][1]));
    let wbnb: Address = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c".parse().unwrap();
    // partial — один пул сразу в монету выхода; остальные записи BSC — через WBNB и пул V3 WBNB/USDT.
    let (id, chain, route, wrapped) = if name == "ethereum" {
        ctx.place = Place { id: "eth_dex", all: &["bsc_dex", "eth_dex"] };
        ("eth_dex", "ethereum", vec![(kind, pool, coin, usd)], coin)
    } else if name == "partial" {
        ("bsc_dex", "bsc", vec![(kind, pool, coin, usd)], wbnb)
    } else {
        let last = "0x172fcd41e0913e95784454622d1c3724f546f849".parse().unwrap();
        let hops = vec![(kind, pool, coin, wbnb), ("pancakeswap_v3", last, wbnb, usd)];
        ("bsc_dex", "bsc", hops, wbnb)
    };
    let own = Scope::Venue(id.into());
    for (k, scope, val) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("dex.chain", own.clone(), json!(chain)),
        ("dex.evm_chain_id", own.clone(), v["chain_id"].clone()),
        ("dex.native_wrapped", own.clone(), json!(format!("{wrapped:#x}"))),
        ("exec.dex_slippage_pct", own.clone(), json!("0.5")),
        ("bsc.node_http_rps", own.clone(), json!(100)),
        ("bsc.node_http_url", own, json!(url)),
    ] {
        ctx.settings.set(k, scope, Some(val), "тест").await.unwrap();
    }
    let pools = route
        .into_iter()
        .map(|(kind, a, x, y)| route_common::base(kind, Some(500), a, x, y))
        .collect();
    let (tx, events) = channel(16);
    let env = Env {
        heads: Default::default(),
        stats: Default::default(),
        gas: Default::default(),
        inflows: Default::default(),
        allow: Default::default(),
        wake: Default::default(),
        ctx,
    };
    let out = MustOut::new(tx, &env.ctx.settings, &env.ctx.journal);
    env.stats.set_out(out);
    Net { v, env, pools, events, asked, now }
}

impl Net {
    /// План бота, из которого получается записанный вызов: шаги записи без WRAP_ETH и проверки баланса.
    fn plan(&self, name: &str, min: U256) -> Plan {
        *self.now.lock().unwrap() = name.into();
        let calls = case(&self.v, name)["calls"].as_array().unwrap();
        let call = calls.iter().find(|c| c["to"] == self.v["router"]).unwrap();
        let data: alloy_primitives::Bytes = call["input"].as_str().unwrap().parse().unwrap();
        let x = IUniversalRouter::executeCall::abi_decode(&data).unwrap();
        let mut steps: Vec<_> = x.commands.iter().copied().zip(x.inputs).collect();
        steps.pop();
        let native = steps[0].0 == WRAP_ETH;
        if native {
            steps.remove(0);
        }
        let who = (vec![], addr(&self.v["router"]), addr(&self.v["wallet"]));
        let p = Plan::new(&self.env.ctx, who, addr(&self.v["usd"]), steps, min, x.deadline);
        let wrap = if native { Wrap::Wrap(self.sold()) } else { Wrap::None };
        p.unwrap().with_native(wrap)
    }

    fn sold(&self) -> U256 {
        self.v["amount"].as_str().unwrap().parse().unwrap()
    }

    pub fn received(&self) -> U256 {
        self.v["received"].as_str().unwrap().parse().unwrap()
    }

    pub fn req(&self, floor: Option<Decimal>) -> TradeRequest {
        let mut r = req(Side::Sell, &bounded());
        r.asset.contract = Some(addr(&self.v["coin"]));
        r.remeasure = floor.map(|floor| Remeasure { floor, tax_seen_pct: None, any_executor: false, limit: None, shown: false });
        r
    }

    fn at(&self) -> Base {
        self.v["block"].as_u64().unwrap().into()
    }

    pub async fn check(&self, name: &str, min: U256, r: &TradeRequest) -> Result<Option<GatewayError>, GatewayError> {
        let pools: Vec<_> = self.pools.iter().collect();
        ur_remeasure::check(&self.env, r, &self.plan(name, min), &pools, self.at()).await
    }

    /// Замер при выходе модели на 5 % больше записанного и модельном налоге 0 — «цена ушла на 5 %».
    pub async fn measure(&self, r: &TradeRequest, orig: GatewayError) -> Result<(Plan, String, Decimal), GatewayError> {
        self.measure_as(r, orig, Decimal::ZERO).await
    }

    /// То же при модельном налоге `tax`, %.
    pub async fn measure_as(&self, r: &TradeRequest, orig: GatewayError, tax: Decimal) -> Result<(Plan, String, Decimal), GatewayError> {
        let dec = if self.v["net"] == "ethereum" { 6 } else { 18 };
        let exp = [(to_decimal(self.received(), dec).unwrap() / d("0.95"), tax)];
        let (pools, one) = (self.pools.iter().collect::<Vec<_>>(), U256::from(1u8));
        let (probe, sums) = (self.plan("замер", one), (self.received(), dec));
        ur_remeasure::measure(&self.env, r, probe, &pools, self.at(), &exp, sums, orig).await
    }

    pub fn gap(&mut self) -> Option<ExitGap> {
        std::iter::from_fn(|| self.events.try_recv().ok()).find_map(|e| match e {
            MarketEvent::ExitGap(g) => Some(g),
            _ => None,
        })
    }

    pub async fn journal(&self) -> String {
        self.env.ctx.journal.flushed().await;
        let all = self.env.ctx.journal.list(100, None).await.unwrap();
        all.iter().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}
