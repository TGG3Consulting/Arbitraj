//! Measured from signing of the common swap to the production HTTP-start marker.
//! Every request is decoded by a local receiver. No RPC or live builder is used.
use super::*;
use crate::{
    core::types::{Asset, Side, TradeRequest},
    gateway::tip_budget::{self, ProfitBudget},
    secrets::crypto::KdfParams,
    settings::scope::Scope,
    venues::bsc_dex::{exec::swap_ctx::SwapCtx, settings_epoch},
};
use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use axum::{Json, Router, extract::State, routing::post};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

type Received = Arc<Mutex<Vec<TxEnvelope>>>;

/// Сроки ожидания событий — только против зависания: на загруженном раннере шаг длится секунды, а порядок событий проверяют
/// ящики подписи и приёмники, не часы. Шаг < удержание писателя < весь круг < срок бюджета (120 с).
const STEP: Duration = Duration::from_secs(20);
const HELD: Duration = Duration::from_secs(40);
const ROUND: Duration = Duration::from_secs(60);

async fn receive(State(seen): State<Received>, Json(body): Json<Value>) -> Json<Value> {
    let raw = ["/params/0/txs/0", "/params/txs/0", "/params/0"]
        .into_iter()
        .find_map(|p| body.pointer(p).and_then(Value::as_str))
        .unwrap();
    let wire = alloy_primitives::hex::decode(raw.trim_start_matches("0x")).unwrap();
    let tx = TxEnvelope::decode_2718(&mut wire.as_slice()).unwrap();
    if body["method"] == "blxr_submit_bundle" {
        let has_tip = tx.input().starts_with(&executeWithTipCall::SELECTOR);
        assert_eq!(
            body.pointer("/params/mev_builders"),
            has_tip.then(|| json!({"all":""})).as_ref()
        );
    }
    let hash = *tx.tx_hash();
    seen.lock().unwrap().push(tx);
    Json(json!({"jsonrpc":"2.0","id":1,"result":hash}))
}

async fn set(ctx: &Ctx, scope: Scope, key: &str, val: Value) {
    ctx.settings
        .set(key, scope, Some(val), "local-loopback")
        .await
        .unwrap();
}

const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};
async fn setup() -> (Ctx, Vec<Ready>, Vec<Received>) {
    let ctx = settings_epoch::tests::ctx("tip-transport")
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
    ctx.vault
        .create(Zeroizing::new("local-fixture".into()), KDF)
        .await
        .unwrap();
    set(
        &ctx,
        Scope::Venue("bsc_dex".into()),
        "dex.evm_chain_id",
        json!(56),
    )
    .await;
    for (name, n) in [
        ("http.timeout_ms", 5000),
        ("http.body_idle_ms", 5000),
        ("http.total_ms", 10000),
        ("http.max_body_bytes", 1000000),
    ] {
        set(&ctx, Scope::Global, name, json!(n)).await;
    }
    let mut ready = vec![];
    let mut witnesses = vec![];
    for (i, ch) in send::channels::ALL
        .iter()
        .copied()
        .filter(|c| c.tips || c.id == "blockrazor")
        .enumerate()
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen: Received = Default::default();
        let router = Router::new()
            .route("/", post(receive))
            .with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let scope = Scope::Channel(ch.id.into());
        if let Some(secret) = ch.secret() {
            ctx.vault
                .change(
                    Zeroizing::new("local-fixture".into()),
                    &secret,
                    Some(Zeroizing::new("test-channel".into())),
                    KDF,
                )
                .await
                .unwrap();
        }
        for (name, v) in [
            ("channel.enabled", json!(true)),
            ("channel.url", json!(url)),
            (
                "channel.method",
                json!(if ch.bundle.is_some() {
                    "bundle"
                } else {
                    "single"
                }),
            ),
            ("channel.min_gas_price_gwei", json!("1")),
        ] {
            set(&ctx, scope.clone(), name, v).await;
        }
        if ch.tips {
            let addr = match ch.id {
                "bloxroute_cloud" => "0x6374Ca2da5646C73Eb444aB99780495d61035f9b",
                "nodereal" | "nodereal_api" => "0x216dfead2298B9044847073206B0671a360E67b7",
                "jetbuilder" => "0xe89c42BC188c993273Ab34231e12ae60c73042E4",
                "club48" => "0x4848489f0b2BEdd788c696e2D79b6b69D7484848",
                "blockrazor_builder" => "0xc7d4187cBda07F4b5be04418B9723b5faF65dB5C",
                "flashblock" => "0xfb888290676ba64063ae7b165dae41511aab36ed",
                id => panic!("missing recorded builder {id}"),
            }
            .parse::<Address>()
            .unwrap();
            for (name, v) in [
                ("channel.tip_address", json!(addr)),
                (
                    "channel.tip_matrix",
                    json!([{"from":"0","to":null,"pct":(i+1).to_string()}]),
                ),
                ("channel.tip_matrix_enabled", json!(true)),
            ] {
                set(&ctx, scope.clone(), name, v).await;
            }
        }
        ready.push(send::ready::prepare(&ctx, ch).unwrap());
        witnesses.push(seen);
    }
    (ctx, ready, witnesses)
}

fn recorded_call() -> (Address, Bytes) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json");
    let journal: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let call = &journal
        .iter()
        .find(|row| row["method"] == "eth_simulateV1")
        .unwrap()["params"][0]["blockStateCalls"][0]["calls"][0];
    (
        call["to"].as_str().unwrap().parse().unwrap(),
        call["input"].as_str().unwrap().parse().unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn loopback_channel_signature_and_latency() {
    let (ctx, ready, witnesses) = setup().await;
    let (executor, data) = recorded_call();
    let key: PrivateKeySigner = "4646464646464646464646464646464646464646464646464646464646464646"
        .parse()
        .unwrap();
    let from = key.address();
    let parse = SwapCtx {
        wallet: Some(from),
        ..Default::default()
    };
    let mut req = TradeRequest {
        venue: ctx.venue(),
        asset: Asset {
            chain: None,
            ticker: "fixture".into(),
            contract: Some(executor),
        },
        side: Side::Sell,
        qty: Decimal::ONE,
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: String::new(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    };
    let stats = Stats::default();
    let cap = U256::from(1_000_000_000u64);
    let price = TxPrice::Legacy(cap);
    let budget = ProfitBudget {
        profit_usdt: Decimal::from(15),
        planned_gross: None,
        rate_capacity_usdt: None,
        min_usdt: Decimal::ONE,
        native_usdt: Some(Decimal::from(600)),
        expires: Instant::now() + Duration::from_secs(120),
    };
    let rounds = if std::env::var_os("TIP_TIMING_ARTIFACT").is_some() {
        100
    } else {
        2
    };
    let mut samples: BTreeMap<(&str, &str), Vec<i64>> = BTreeMap::new();
    for i in 0..2 * rounds + 9 {
        let budget=ProfitBudget {expires:Instant::now()+Duration::from_secs(120),..budget};
        let slow = i == rounds * 2;
        let expired = i == rounds * 2 + 1;
        let stalled = i == rounds * 2 + 2;
        let blocked = i == rounds * 2 + 3;
        let broken = i == rounds * 2 + 4;
        let landed = i == rounds * 2 + 5;
        let toggle = i == rounds * 2 + 8;
        let committed = i == rounds * 2 + 6;
        let only_stalled_expires = i == rounds * 2 + 7;
        // Alternate baseline and candidate; identical inputs and writers on the same runner.
        let matrix =
            i % 2 == 1 || slow || toggle || stalled || only_stalled_expires || blocked || broken || landed || committed;
        let nonce = 1000 + i as u64;
        req.deal_id = format!("loopback-{nonce}");
        let start = Utc::now();
        let signed = price
            .sign(
                &ctx,
                &key,
                "bench",
                56,
                nonce,
                300_000,
                (TxKind::Call(executor), U256::ZERO, data.clone()),
            )
            .unwrap();
        let mut expected = BTreeMap::new();
        let times = send::MEASURE_POSTS
            .scope(Mutex::default(), async {
                if matrix {
                    let payments: BTreeMap<_, _> = ready
                        .iter()
                        .filter_map(|r| {
                            let (table, to) = ctx
                                .settings
                                .channel_payment(&Scope::Channel(r.ch.id.into()))?;
                            send::matrix_plan::quote(&table, to, budget, cap, 90_000)
                                .map(|p| (r.ch.id, p))
                        })
                        .collect();
                    assert_eq!(payments.len(), ready.len() - 1);
                    expected = payments.clone();
                    let mut plan = Plan {
                        flash: None,
                        router_floor: None,
                        executor,
                        signed: Default::default(),
                        policies: payments
                            .keys()
                            .map(|id| {
                                (
                                    *id,
                                    ctx.settings
                                        .channel_payment(&Scope::Channel((*id).into()))
                                        .unwrap()
                                        .0,
                                )
                            })
                            .collect(),
                        payments,
                        extra_wei: U256::ZERO,
                        expires: if only_stalled_expires {
                            Instant::now() + Duration::from_millis(60)
                        } else if expired {
                            Instant::now()
                        } else {
                            budget.expires
                        },
                        slow: slow.then_some("jetbuilder"),
                    };
                    if only_stalled_expires {
                        plan.payments.retain(|id,_|*id=="jetbuilder");
                    }
                    if expired || broken || only_stalled_expires {
                        expected.clear();
                    }
                    let run = async {
                        plan.sign_early(&ctx, &key, 56, nonce, 300_000, U256::ZERO, &data, price);
                        // A missing signer must not stall ready siblings. Their actual HTTP receipts
                        // release this mailbox, independent of CI scheduler speed.
                        let mut held_signer = if slow || stalled || toggle || only_stalled_expires {
                            let (tx, rx) = tokio::sync::watch::channel(None);
                            let original=plan.signed.insert("jetbuilder",rx);
                            Some((tx,original))
                        } else {
                            None
                        };
                        let unblock_slow = async {
                            // Медленный подписант (slow): его ящик закрыт, пока POST всех прочих каналов не приняты.
                            // Кто-то ждёт его — круг не кончится (ROUND).
                            if slow || stalled || toggle {
                                while !ready.iter().zip(&witnesses)
                                    .all(|(r,w)|r.ch.id=="jetbuilder" || !w.lock().unwrap().is_empty()) {
                                    tokio::task::yield_now().await;
                                }
                                assert!(witnesses[ready.iter().position(|r|r.ch.id=="jetbuilder").unwrap()].lock().unwrap().is_empty());
                                if toggle || slow {
                                    if toggle {
                                        set(&ctx,Scope::Channel("jetbuilder".into()),"channel.tip_matrix_enabled",json!(false)).await;
                                    }
                                    let (tx,Some(mut signer))=held_signer.take().unwrap() else {panic!("jetbuilder signer absent")};
                                    tx.send_replace(signer.wait_for(Option::is_some).await.unwrap().clone());
                                } else {
                                    // A lost worker is a bare fallback for this lane only.
                                    drop(held_signer.take());
                                }
                            }
                        };
                        let send=async {
                        let manifest = if committed {
                            // All signatures are ready at root commit. Freeze the ledger writer below:
                            // both bare and paid POSTs must complete while its next transaction is blocked.
                            for rx in plan.signed.values_mut() {
                                rx.wait_for(Option::is_some).await.unwrap();
                            }
                            let manifest = tip_variants::root_claim_inline(
                                &ctx, signed.hash, from, nonce, plan.inline_snapshot(),
                            ).await.unwrap();
                            assert!(manifest.inline_pending);
                            assert_eq!(manifest.variants.len(), plan.payments.len());
                            manifest
                        } else {
                            tip_variants::root_claim(&ctx,signed.hash,from,nonce).await.unwrap()
                        };
                        if broken {
                            ctx.journal.db().wallet().write(|db| db.execute_batch(
                                "CREATE TEMP TRIGGER reject_channel_alias BEFORE INSERT ON core_state WHEN NEW.kind='channel_swap_alias' BEGIN SELECT RAISE(ABORT,'forced alias write failure'); END;"
                            )).await.unwrap();
                        }
                        if blocked || broken {
                            for slot in plan.signed.values_mut() {
                                slot.wait_for(Option::is_some).await.unwrap();
                            }
                        }
                        if landed {
                            let mut held=Vec::new();
                            for slot in plan.signed.values_mut(){
                                let (tx,rx)=tokio::sync::watch::channel(None);
                                held.push(tx);
                                *slot=rx;
                            }
                            let receipt=serde_json::from_value(json!({"status":"0x1","transactionHash":signed.hash,"blockNumber":"0x2","blockHash":format!("{:#x}",alloy_primitives::B256::repeat_byte(66)),"transactionIndex":"0x0","gasUsed":"0x5208","effectiveGasPrice":"0x1","logs":[]})).unwrap();
                            let observe=async {
                                tokio::time::timeout(STEP,async {
                                    while witnesses.iter().all(|w|w.lock().unwrap().is_empty()){tokio::task::yield_now().await;}
                                }).await.expect("bare POST before alias preparation");
                                tip_variants::record(&ctx,&manifest,&receipt,None).await.unwrap();
                                drop(held); // wake every paid lane after another observer finalized this exact nonce
                            };
                            let send=plan.dispatch(&ctx,&stats,&ready,&signed.raw,1,Terms::default(),manifest.clone());
                            let (res,())=tokio::join!(send,observe);
                            return res;
                        }
                        let dispatch=plan.dispatch(&ctx,&stats,&ready,&signed.raw,1,Terms::default(),manifest);
                        if !blocked && !committed {return dispatch.await;}
                        // Freeze the actual SQLite writer after the root commit and before the first alias.
                        // The free HTTP receiver must already have seen the bare hash while all paid ones wait.
                        let (unlock,wait)=std::sync::mpsc::channel();
                        let (entered,started)=tokio::sync::oneshot::channel();
                        let db=ctx.journal.db().clone();
                        let writer=tokio::spawn(async move{ db.wallet().write(move|_|{
                            let _=entered.send(());
                            wait.recv_timeout(HELD).map_err(|_|rusqlite::Error::InvalidQuery)?;
                            Ok(())
                        }).await.unwrap()});
                        started.await.unwrap();
                        let inspect=async {
                            let free=ready.iter().position(|r|!plan.payments.contains_key(r.ch.id)).unwrap();
                            tokio::time::timeout(STEP,async {
                                while witnesses[free].lock().unwrap().is_empty(){tokio::task::yield_now().await;}
                            }).await.expect("free POST must pass a stopped alias writer");
                            assert_eq!(*witnesses[free].lock().unwrap()[0].tx_hash(),signed.hash);
                            if committed {
                                tokio::time::timeout(STEP,async {
                                    while witnesses.iter().any(|w| w.lock().unwrap().is_empty()) {
                                        tokio::task::yield_now().await;
                                    }
                                }).await.expect("every inline paid POST must pass a stopped alias writer");
                            } else {
                                assert!(witnesses.iter().enumerate().all(|(i,w)|i==free || w.lock().unwrap().is_empty()));
                            }
                            let saved=tip_variants::load(&ctx,signed.hash).await.unwrap().unwrap();
                            assert_eq!(saved.variants.len(), if committed {plan.payments.len()} else {0});
                            assert_eq!(tip_variants::proof(&ctx,&saved).await.unwrap().request.deal_id,req.deal_id);
                            unlock.send(()).unwrap();writer.await.unwrap();
                        };
                        let (res,())=tokio::join!(dispatch,inspect);
                        res
                        };
                        tokio::join!(send,unblock_slow).0
                    };
                    if toggle || stalled {
                        expected.remove("jetbuilder");
                    }
                    let scoped = tip_budget::scope(
                        Some(budget),
                        tip_variants::with_trade(&req, &parse, run),
                    );
                    let result = tokio::time::timeout(ROUND, scoped)
                        .await.expect("stalled signer or ledger prevented completion");
                    let (d, manifest) = result.unwrap();
                    if broken {
                        ctx.journal.db().wallet().write(|db|db.execute_batch("DROP TRIGGER reject_channel_alias")).await.unwrap();
                        assert!(tip_variants::load(&ctx,signed.hash).await.unwrap().unwrap().variants.is_empty());
                    }
                    assert_eq!(manifest.unwrap().variants.len(), if landed {0} else {expected.len()},
                        "round={i} stalled={stalled} expiry={only_stalled_expires} toggle={toggle}");
                    assert_eq!(d.accepted.len(), if landed {1} else {ready.len()});
                } else {
                    let d = send::dispatch(
                        &ctx,
                        &stats,
                        &ready,
                        &signed.raw,
                        None,
                        1,
                        Terms::default(),
                    )
                    .await
                    .unwrap();
                    assert_eq!(d.accepted.len(), ready.len());
                }
                send::MEASURE_POSTS.with(|times| times.lock().unwrap().clone())
            })
            .await;
        assert_eq!(times.len(), if landed { 1 } else { ready.len() });
        for (channel, t) in times {
            let us = (t - start).num_microseconds().unwrap();
            let mode = if landed {
                "already_included"
            } else if committed {
                "paid_at_root"
            } else if blocked {
                "alias_writer_blocked"
            } else if broken {
                "alias_write_failed"
            } else if only_stalled_expires {
                "single_signer_expiry"
            } else if stalled {
                "signer_timeout"
            } else if toggle {
                "changed_policy"
            } else if expired {
                "expired"
            } else if slow {
                "delayed"
            } else if matrix {
                "matrix"
            } else {
                "baseline"
            };
            samples.entry((mode, channel)).or_default().push(us);
        }
        for (r, seen) in ready.iter().zip(&witnesses) {
            let mut seen = seen.lock().unwrap();
            if landed && expected.contains_key(r.ch.id) {
                assert!(seen.is_empty());
                continue;
            }
            assert_eq!(seen.len(), 1);
            let tx = seen.pop().unwrap();
            assert_eq!(tx.chain_id(), Some(56));
            assert_eq!(tx.to(), Some(executor));
            assert_eq!(tx.nonce(), nonce);
            if let Some(p) = expected.get(r.ch.id) {
                let wrapper = executeWithTipCall::abi_decode(tx.input()).unwrap();
                assert_eq!(wrapper.swapCall, data);
                assert_eq!(
                    (wrapper.recipient, wrapper.tipWei, tx.value()),
                    (p.recipient, p.amount_wei, p.amount_wei)
                );
                assert_ne!(*tx.tx_hash(), signed.hash);
            } else {
                assert_eq!(*tx.tx_hash(), signed.hash);
                assert_eq!(tx.input(), &data);
            }
        }
        // The lower-level benchmark stops at dispatch. Emulate the completed
        // wallet queue between independent rounds, outside the measured interval.
        crate::venues::bsc_dex::wallet::queue_store::save_checked(
            &ctx,
            &crate::core::types::WalletQueueState::Free,
        )
        .await
        .unwrap();
    }
    let mut report = Vec::new();
    for ((mode, channel), mut v) in samples {
        v.sort_unstable();
        let pct = |p: usize| v[(v.len() * p).div_ceil(100) - 1];
        report.push(json!({"mode":mode,"channel":channel,"samples":v.len(),"p50_us":pct(50),"p95_us":pct(95),"max_us":v.last()}));
    }
    if let Some(path) = std::env::var_os("TIP_TIMING_ARTIFACT") {
        std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
}
#[path = "variant_send_replay_tests.rs"]
mod replay;

#[path = "ur_tip_dispatch_tests.rs"]
mod direct_router;
