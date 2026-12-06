//! Restart before the root write, with the original BELDEX calldata, receipt and ordering.
use super::*;
use crate::{
    core::types::{Asset, Side, TradeRequest, WalletQueueState},
    settings::scope::Scope,
    venues::bsc_dex::{
        exec::swap_ctx::SwapCtx, send::tip_variants, settings_epoch, wallet::nonce::Nonces,
    },
};
use axum::{Json, Router, routing::post};
use rust_decimal::Decimal;
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[tokio::test]
async fn confirmed_matching_bare_is_recoverable_after_restart_before_root_commit() {
    let raw: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/bsc_ur_tip/beldex-call.json"
    ))
    .unwrap();
    let receipt: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/bsc_ur_tip/beldex-receipt.json"
    ))
    .unwrap();
    let tx: Transaction = serde_json::from_value(raw.clone()).unwrap();
    let height = u64::from_str_radix(
        receipt["blockNumber"]
            .as_str()
            .unwrap()
            .trim_start_matches("0x"),
        16,
    )
    .unwrap();
    let index = usize::from_str_radix(
        receipt["transactionIndex"]
            .as_str()
            .unwrap()
            .trim_start_matches("0x"),
        16,
    )
    .unwrap();
    let nonce = tx.nonce.to::<u64>();
    let bad = Arc::new(AtomicBool::new(true));
    let changing = bad.clone();
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let serve = tokio::spawn(async move {
        let handler = move |Json(request): Json<Value>| {
            let raw = raw.clone();
            let receipt = receipt.clone();
            let bad = changing.load(Ordering::Relaxed);
            async move {
                let p = &request["params"];
                let result = match request["method"].as_str().unwrap() {
                    "eth_chainId" => json!("0x38"),
                    "eth_blockNumber" => json!(format!("{:#x}", height + 16)),
                    "eth_getTransactionCount" => {
                        let b = u64::from_str_radix(
                            p[1].as_str().unwrap().trim_start_matches("0x"),
                            16,
                        )
                        .unwrap();
                        json!(format!("{:#x}", nonce + u64::from(b >= height)))
                    }
                    "eth_getBlockByNumber" => {
                        let full = p[1] == true;
                        let mut entries = vec![
                            if full {
                                let mut other = raw.clone();
                                other["from"] = json!(Address::ZERO);
                                other
                            } else {
                                json!(B256::ZERO)
                            };
                            index
                        ];
                        let mut ours = raw.clone();
                        if bad {
                            ours["input"] = json!("0x");
                        }
                        entries.push(if full { ours } else { raw["hash"].clone() });
                        json!({"number":receipt["blockNumber"],"hash":receipt["blockHash"],"transactions":entries})
                    }
                    "eth_getTransactionReceipt" => receipt,
                    method => panic!("unexpected recovery call {method}"),
                };
                Json(json!({"jsonrpc":"2.0","id":request["id"],"result":result}))
            }
        };
        axum::serve(server, Router::new().route("/", post(handler)))
            .await
            .unwrap();
    });
    let ctx = settings_epoch::tests::ctx("preintent-orphan")
        .await
        .with_account("bench");
    ctx.settings
        .accounts()
        .add(
            "bench",
            "bench",
            "wallet.bench.key",
            "bsc_dex:bench",
            "test",
        )
        .await
        .unwrap();
    let venue = Scope::Venue("bsc_dex".into());
    for (key, scope, v) in [
        ("dex.evm_chain_id", venue.clone(), json!(56)),
        ("bsc.node_http_url", venue.clone(), json!(url)),
        ("bsc.node_http_rps", venue.clone(), json!(1000)),
        ("send.deposit_confirmations", venue, json!(1)),
        ("http.timeout_ms", Scope::Global, json!(3000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(8000)),
        ("http.max_body_bytes", Scope::Global, json!(2_000_000)),
    ] {
        ctx.settings.set(key, scope, Some(v), "test").await.unwrap();
    }
    let request = TradeRequest {
        venue: ctx.venue(),
        side: Side::Buy,
        asset: Asset {
            chain: None,
            contract: None,
            ticker: "BELDEX".into(),
        },
        qty: Decimal::new(8732, 1),
        worst_price: Decimal::ONE,
        deal_id: "20261203165413037BELDEX".into(),
        route: None,
        exit_position: false,
        remeasure: None,
    };
    let parse = SwapCtx {
        wallet: Some(tx.from),
        ..Default::default()
    };
    let intent = preintent::Intent {
        chain: 56,
        wallet: tx.from,
        nonce,
        venue: ctx.venue().0,
        account: ctx.account.clone(),
        queue: ctx.wallet().unwrap().queue_key,
        start_block: height - 5,
        to: tx.to.unwrap(),
        value: tx.value,
        input_hash: keccak256(&tx.input),
        anchor: B256::repeat_byte(12),
        proof: tip_variants::TradeProof {
            request,
            parse,
            account: ctx.account.clone(),
            native_usdt: Some(Decimal::from(600)),
        },
    };
    preintent::reserve(&ctx, &intent).await.unwrap();
    let restored = Nonces::default();
    restored.restore(&ctx).await;
    let queue = restored.queue_ref();
    assert!(matches!(
        recover(&ctx, &queue, tx.from, nonce, intent.anchor)
            .await
            .unwrap(),
        Recovery::Foreign(_)
    ));
    assert!(
        matches!(queue.state(), WalletQueueState::Halted {hash:Some(h),..} if h==intent.anchor)
    );
    assert!(tip_variants::load(&ctx, tx.hash).await.unwrap().is_none());
    bad.store(false, Ordering::Relaxed);
    let Recovery::Adopted(m) = recover(&ctx, &queue, tx.from, nonce, intent.anchor)
        .await
        .unwrap()
    else {
        panic!("confirmed bare transaction was not adopted");
    };
    assert_eq!(m.root, tx.hash);
    assert!(m.variants.is_empty());
    assert_eq!(
        tip_variants::proof(&ctx, &m).await.unwrap().request.deal_id,
        "20261203165413037BELDEX"
    );
    let after = Nonces::default();
    after.restore(&ctx).await;
    assert!(
        matches!(after.state(), WalletQueueState::Halted {hash:Some(h),nonce:Some(n),..} if h==tx.hash && n==nonce)
    );
    assert!(
        preintent::load(&ctx, tx.from, nonce)
            .await
            .unwrap()
            .is_none()
    );
    serve.abort();
}
