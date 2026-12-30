//! End-to-end latency after the final financial decision, including nonce and gas RPCs.
//! Only HTTP loopback fixtures are reachable from this test.
use super::*;
use crate::venues::bsc_dex::{
    exec::{
        atomic_tip,
        executor::{
            code::{self, Version},
            onchain,
        },
        txs,
    },
    wallet::nonce::Nonces,
};
use alloy_primitives::B256;
use std::sync::atomic::{AtomicU64, Ordering};

type RpcObservation = (String, chrono::DateTime<Utc>);

#[derive(Clone)]
struct Node {
    executor: Address,
    wallet: Address,
    nonce: Arc<AtomicU64>,
    blox: Value,
    methods: Arc<Mutex<Vec<RpcObservation>>>,
    bare_channel: Received,
}
async fn rpc(State(n): State<Node>, Json(r): Json<Value>) -> Json<Value> {
    let method = r["method"].as_str().unwrap();
    n.methods
        .lock()
        .unwrap()
        .push((method.to_owned(), Utc::now()));
    let p = &r["params"][0];
    let result = match method {
        "eth_chainId" => json!("0x38"),
        "eth_blockNumber" => json!("0x82b130d"),
        "eth_gasPrice" => json!("0x3b9aca00"),
        // Successful chain simulation in raw_rpc.json, case A.
        "eth_estimateGas" => json!("0x2b7e6"),
        "eth_getBalance" => json!("0x56bc75e2d63100000"),
        "eth_getTransactionCount" => json!(format!("0x{:x}", n.nonce.load(Ordering::Relaxed))),
        "eth_getCode" => {
            let target: Address = serde_json::from_value(p.clone()).unwrap();
            if target == n.executor {
                json!(code::runtime_of(Version::V6).unwrap())
            } else if target == n.executor.create(1) {
                json!(code::engine_v6().unwrap())
            } else if n.blox["address"]
                .as_str()
                .unwrap()
                .parse::<Address>()
                .unwrap()
                == target
            {
                n.blox["code"].clone()
            } else if n.blox["implementation"]["address"]
                .as_str()
                .unwrap()
                .parse::<Address>()
                .unwrap()
                == target
            {
                n.blox["implementation"]["code"].clone()
            } else {
                json!("0x")
            }
        }
        "eth_getStorageAt" => {
            let slot: B256 = serde_json::from_value(r["params"][1].clone()).unwrap();
            let a = if Some(r["params"][0].as_str().unwrap().to_lowercase())
                == n.blox["address"].as_str().map(str::to_lowercase)
            {
                n.blox["implementation"]["address"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap()
            } else if slot == B256::from(U256::from(2)) {
                n.executor.create(1)
            } else if slot == code::owner_slot().unwrap() {
                n.wallet
            } else {
                Address::repeat_byte(0xdd)
            };
            json!(a.into_word())
        }
        // Root is sent to the bare endpoint. Only that transaction actually lands in these scenarios.
        "eth_getTransactionReceipt" | "eth_getBlockByNumber" => {
            let bare = n.bare_channel.lock().unwrap();
            let tx = bare
                .last()
                .expect("at least one selected channel received the bare swap");
            let block = 135328859 + tx.nonce() - 1000;
            let tag = format!("0x{block:x}");
            let bh = alloy_primitives::keccak256(block.to_be_bytes());
            if method == "eth_getBlockByNumber" {
                assert_eq!(p, &json!(tag));
                json!({"number":tag,"hash":bh,"transactions":[tx.tx_hash()]})
            } else if p == &json!(tx.tx_hash()) {
                n.nonce.fetch_max(tx.nonce() + 1, Ordering::Relaxed);
                json!({"transactionHash":p,"blockNumber":tag,"blockHash":bh,"transactionIndex":"0x0",
                       "status":"0x1","gasUsed":"0x2b7e6","effectiveGasPrice":"0x3b9aca00","logs":[]})
            } else {
                Value::Null
            }
        }
        _ => panic!("unexpected node call: {method}"),
    };
    Json(json!({"jsonrpc":"2.0","id":r["id"],"result":result}))
}

/// Rebase the fixture's block clock to the replay clock before publishing, as the BSC head worker does.
fn publish(heads: &crate::venues::bsc_dex::node::heads::Heads, number: u64) {
    let millis = Utc::now().timestamp_millis() as u64;
    heads.remember_time(
        number,
        crate::venues::bsc_dex::node::head_age::BlockTime {
            secs: millis / 1000,
            millis,
        },
    );
    heads.observe(number);
}

#[cfg(debug_assertions)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn final_admission_to_channel_post() {
    replay_archived_swap().await;
}

#[cfg(not(debug_assertions))]
#[test]
fn final_admission_to_channel_post() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .thread_name("swap-replay")
        .thread_stack_size(2 * 1024 * 1024)
        .build()
        .unwrap();
    runtime.block_on(async {
        tokio::spawn(async {
            assert_eq!(std::thread::current().name(), Some("swap-replay"));
            replay_archived_swap().await;
        }).await.unwrap();
    });
}

async fn replay_archived_swap() {
    let (ctx, ready, witnesses) = setup().await;
    let (executor, data) = recorded_call();
    let test_key = "4646464646464646464646464646464646464646464646464646464646464646";
    let key: PrivateKeySigner = test_key.parse().unwrap();
    ctx.vault
        .change(
            Zeroizing::new("local-fixture".into()),
            "wallet.bench.key",
            Some(Zeroizing::new(test_key.into())),
            KDF,
        )
        .await
        .unwrap();
    let node = Node {
        executor,
        blox: serde_json::from_slice::<Value>(
            &std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("contracts/evmtest/fixtures/bsc-tip-recipients.json"),
            )
            .unwrap(),
        )
        .unwrap()["providers"]["bloxroute_cloud"]
            .clone(),
        wallet: key.address(),
        nonce: Arc::new(AtomicU64::new(1000)),
        methods: Default::default(),
        bare_channel: witnesses[ready.iter().position(|r| !r.ch.tips).unwrap()].clone(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route("/", post(rpc)).with_state(node.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let scope = Scope::Venue("bsc_dex".into());
    for (key, val) in [
        ("bsc.node_http_url", json!(url)),
        ("bsc.node_http_rps", json!(10000)),
        ("dex.gas_ticker", json!("BNB")),
        ("dex.gas_mode", json!("legacy")),
        ("send.gas_price_markup_pct", json!("0")),
        ("send.max_wait_blocks", json!(5)),
        ("send.bundle_max_blocks", json!(2)),
        ("send.cancel_gas_bump_pct", json!("12.5")),
        ("feed.stale_after_ms", json!(5000)),
        ("feed.max_block_age_ms", json!(5000)),
        ("send.replaced_confirm_blocks", json!(20)),
        ("send.cancel_max_gas_gwei", json!("5")),
        ("send.cancel_max_attempts", json!(3)),
        ("send.queue_max_wait_s", json!(30)),
        ("send.deposit_confirmations", json!(3)),
        ("send.gas_limit_margin_pct", json!("20")),
        ("dex.quoter_check_s", json!(300)),
    ] {
        set(&ctx, scope.clone(), key, val).await;
    }
    ctx.settings
        .accounts()
        .set_executor_at(
            "bsc_dex",
            "bench",
            Some(format!("{executor:#x}")),
            "fixture",
        )
        .await
        .unwrap();
    assert_eq!(
        onchain::ensure(&ctx, executor, key.address())
            .await
            .unwrap(),
        Version::V6
    );
    let warmer = tokio::spawn(atomic_tip::warm(ctx.clone()));
    let recipient = ctx
        .settings
        .channel_payment(&Scope::Channel("jetbuilder".into()))
        .unwrap()
        .1;
    tokio::time::timeout(Duration::from_secs(10), async {
        while atomic_tip::capability(&ctx, TxKind::Call(executor), &data, recipient).is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    warmer.abort();
    let env = txs::Env {
        ctx: ctx.clone(),
        heads: Default::default(),
        stats: Default::default(),
        gas: Default::default(),
        inflows: Default::default(),
        allow: Default::default(),
        wake: Default::default(),
    };
    publish(&env.heads, 135328859);
    let nonces = Nonces::default();
    let rounds = if std::env::var_os("TIP_TIMING_ARTIFACT").is_some() {
        100
    } else {
        2
    };
    let mut rows: BTreeMap<(&str, &str), Vec<i64>> = BTreeMap::new();
    let mut early_signatures = BTreeMap::new();
    let mut phase_samples: BTreeMap<(&str, &str), Vec<i64>> = BTreeMap::new();
    for i in 0..2 * rounds {
        let paid = i % 2 == 1;
        let req = TradeRequest {
            venue: ctx.venue(),
            asset: Asset {
                chain: None,
                ticker: "fixture".into(),
                contract: Some(executor),
            },
            side: Side::Sell,
            qty: Decimal::ONE,
            worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
            deal_id: format!("full-{i}"),
            route: None,
            exit_position: false,
            remeasure: None,
            cash: crate::core::types::Cash::Base,
            client_id: None,
        };
        let parse = SwapCtx {
            wallet: Some(key.address()),
            executor: Some(executor),
            ..Default::default()
        };
        let slot = nonces.acquire(&ctx).await.unwrap();
        let budget = ProfitBudget {
            profit_usdt: Decimal::from(15),
            min_usdt: Decimal::ONE,
            planned_gross: None,
            rate_capacity_usdt: None,
            native_usdt: Some(Decimal::from(600)),
            expires: Instant::now() + Duration::from_secs(30),
        };
        // Start immediately after the admission result is fixed. Every ready selection, fee read,
        // gas/nonce/balance query, signature and durable write after that runs in txs::send.
        node.methods.lock().unwrap().clear();
        let head_task = env.heads.clone();
        let next = env.heads.latest().unwrap().number + 1;
        let notify = tokio::spawn(async move {
            let mut block = next;
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                publish(&head_task, block);
                block += 1;
            }
        });
        let start = Utc::now();
        let (done, times) = tokio::time::timeout(
            Duration::from_secs(10),
            send::MEASURE_POSTS.scope(Mutex::default(), async {
                let send = txs::send(&env, &slot, executor, data.clone(), U256::ZERO, txs::Goal::Swap, None);
                let res = tip_budget::scope(
                    paid.then_some(budget),
                    tip_variants::with_trade(&req, &parse, send),
                )
                .await;
                (res, send::MEASURE_POSTS.with(|m| m.lock().unwrap().clone()))
            }),
        )
        .await
        .unwrap();
        notify.abort();
        let done = done.unwrap();
        let n = node.methods.lock().unwrap().clone();
        let (marks, times): (Vec<_>, Vec<_>) = times
            .into_iter()
            .partition(|(id, _)| id.starts_with("phase."));
        let marks: BTreeMap<_, _> = marks.into_iter().collect();
        for &key in marks.keys() {
            if let Some(count) = key.strip_prefix("phase.signed_at_root.") {
                *early_signatures.entry(count).or_insert(0usize) += 1;
            }
        }
        for (label, from, to) in [
            ("nonce_and_gas", "phase.rpc_start", "phase.rpc_done"),
            ("bare_signature", "phase.sign_start", "phase.sign_done"),
            (
                "wallet_balance",
                "phase.balance_start",
                "phase.balance_done",
            ),
            ("durable_claim", "phase.claim_start", "phase.claim_done"),
            (
                "remaining_root_wait",
                "phase.root_wait_start",
                "phase.root_wait_done",
            ),
        ] {
            if let (Some(from), Some(to)) = (marks.get(from), marks.get(to)) {
                phase_samples
                    .entry((if paid { "paid" } else { "bare" }, label))
                    .or_default()
                    .push((*to - *from).num_microseconds().unwrap());
            }
        }
        assert_eq!(times.len(), ready.len());
        let first_post = times.iter().map(|(_, t)| t).min().unwrap();
        let before: Vec<_> = n
            .iter()
            .filter(|(_, t)| t <= first_post)
            .map(|(m, _)| m.as_str())
            .collect();
        for method in [
            "eth_estimateGas",
            "eth_getTransactionCount",
            "eth_getBalance",
        ] {
            assert_eq!(
                before.iter().filter(|m| **m == method).count(),
                1,
                "{method} before send: {before:?}"
            );
        }
        assert!(
            before.iter().all(|m| matches!(
                *m,
                "eth_chainId"
                    | "eth_blockNumber"
                    | "eth_gasPrice"
                    | "eth_estimateGas"
                    | "eth_getTransactionCount"
                    | "eth_getBalance"
            )),
            "unexpected pre-send RPC {before:?}"
        );
        assert!(
            !n.iter()
                .any(|(m, _)| m == "eth_getStorageAt" || m == "eth_getCode")
        );
        for (id, t) in times {
            rows.entry((if paid { "matrix" } else { "baseline" }, id))
                .or_default()
                .push((t - start).num_microseconds().unwrap());
        }
        for (r, w) in ready.iter().zip(&witnesses) {
            let mut seen = w.lock().unwrap();
            assert_eq!(seen.len(), 1);
            let tx = seen.pop().unwrap();
            if paid && r.ch.tips {
                let call = executeWithTipCall::abi_decode(tx.input()).unwrap();
                assert_eq!(call.swapCall, data);
            } else {
                assert_eq!(tx.input(), &data);
                assert_eq!(*tx.tx_hash(), done.chain.hash);
            }
        }
        assert!(done.chain.tip_bnb.is_none());
    }
    let mut output = vec![];
    for ((mode, channel), mut v) in rows {
        v.sort_unstable();
        let pct = |p: usize| v[(v.len() * p).div_ceil(100) - 1];
        output.push(json!({"mode":mode,"channel":channel,"samples":v.len(),"p50_us":pct(50),"p95_us":pct(95),"max_us":v.last()}));
    }
    if let Some(path) = std::env::var_os("TIP_TIMING_ARTIFACT") {
        let path = std::path::PathBuf::from(path).with_file_name("channel-tip-end-to-end.json");
        if !early_signatures.is_empty() {
            std::fs::write(
                path.with_file_name("channel-tip-signed-at-root.json"),
                serde_json::to_vec_pretty(&early_signatures).unwrap(),
            )
            .unwrap();
        }
        if !phase_samples.is_empty() {
            let report: Vec<_> = phase_samples.into_iter().map(|((mode,stage),mut values)| {
                values.sort_unstable();
                let pct = |p:usize| values[(values.len()*p).div_ceil(100)-1];
                json!({"mode":mode,"stage":stage,"samples":values.len(),"p50_us":pct(50),"p95_us":pct(95)})
            }).collect();
            std::fs::write(
                path.with_file_name("channel-tip-phases.json"),
                serde_json::to_vec_pretty(&report).unwrap(),
            )
            .unwrap();
        }
        std::fs::write(path, serde_json::to_vec_pretty(&output).unwrap()).unwrap();
    }
}
