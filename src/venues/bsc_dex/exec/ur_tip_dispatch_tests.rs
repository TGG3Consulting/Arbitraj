//! Signed BSC router variants over the actual channel HTTP dispatch + SQLite recovery paths.
use super::*;
use crate::venues::bsc_dex::send::receipt::Receipt;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn direct_buy_and_sell_dispatch_bare_before_channel_signatures_and_recover_winning_fee() {
    let (ctx, all, observers) = setup().await;
    let (ready, witnesses): (Vec<_>, Vec<_>) = all
        .into_iter()
        .zip(observers)
        .filter(|(r, _)| matches!(r.ch.id, "club48" | "jetbuilder" | "blockrazor"))
        .unzip();
    assert_eq!(ready.len(), 3);
    let key: PrivateKeySigner = "4646464646464646464646464646464646464646464646464646464646464646"
        .parse()
        .unwrap();
    let wallet = key.address();
    let parse = SwapCtx {
        wallet: Some(wallet),
        ..Default::default()
    };
    let fixtures = [
        (
            Side::Buy,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/data/bsc_ur_tip/beldex-call.json"
            )),
        ),
        (
            Side::Sell,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/data/bsc_ur_tip/mnsry-sell-call.json"
            )),
        ),
    ];
    for (round, (side, fixture)) in fixtures.into_iter().enumerate() {
        let case: Value = serde_json::from_str(fixture).unwrap();
        let router: Address = serde_json::from_value(case["to"].clone()).unwrap();
        // Replace the fixture wallet in ABI words; a local fixture key signs this replay.
        let holder = case["from"].as_str().unwrap().trim_start_matches("0x");
        let raw = case["input"]
            .as_str()
            .unwrap()
            .replace(holder, &alloy_primitives::hex::encode(wallet));
        assert_ne!(raw, case["input"].as_str().unwrap());
        let data: Bytes = raw.parse().unwrap();
        let nonce = 1000 + round as u64;
        let req = TradeRequest {
            venue: ctx.venue(),
            asset: Asset {
                chain: None,
                ticker: "fixture".into(),
                contract: Some(router),
            },
            side,
            qty: Decimal::ONE,
            worst_price: Decimal::ONE,
            deal_id: format!("ur-replay-{nonce}"),
            route: None,
            exit_position: false,
            remeasure: None,
        };
        let cap = U256::from(1_000_000_000u64);
        let budget = ProfitBudget {
            profit_usdt: Decimal::from(15),
            planned_gross: None,
            rate_capacity_usdt: None,
            min_usdt: Decimal::ONE,
            native_usdt: Some(Decimal::from(600)),
            expires: Instant::now() + Duration::from_secs(15),
        };
        let price = TxPrice::Legacy(cap);
        let base = price
            .sign(
                &ctx,
                &key,
                "router replay",
                56,
                nonce,
                300_000,
                (TxKind::Call(router), U256::ZERO, data.clone()),
            )
            .unwrap();
        let mut plan = Plan {
            executor: router,
            router_floor: Some(U256::from(1u8)),
            signed: Default::default(),
            payments: Default::default(),
            policies: Default::default(),
            extra_wei: U256::ZERO,
            expires: budget.expires,
            slow: None,
        };
        // With a 10 wei BNB reserve, a wallet with exactly base+reserve
        // cannot fund a native-sale payment. Existing type-2 reserves count once.
        ctx.settings.set("risk.min_bnb_balance", Scope::Global,
            Some(serde_json::json!("0.000000000000000010")), "test").await.unwrap();
        let base_need = U256::from(100u8);
        let reserved = U256::from(110u8);
        assert_eq!(plan.funded_floor(&ctx, U256::ONE, base_need, base_need), Some(reserved));
        assert_eq!(plan.funded_floor(&ctx, U256::ONE, base_need, reserved), Some(reserved));
        assert_eq!(plan.funded_floor(&ctx, U256::ZERO, base_need, base_need), Some(base_need));
        for r in &ready {
            let id = r.ch.id;
            if id == "blockrazor" {
                continue;
            }
            let (table, to) = ctx
                .settings
                .channel_payment(&Scope::Channel(id.into()))
                .unwrap();
            plan.payments.insert(
                id,
                send::matrix_plan::quote(&table, to, budget, cap, 90_000).unwrap(),
            );
            plan.policies.insert(id, table);
        }
        assert_ne!(
            plan.payments["club48"].amount_wei,
            plan.payments["jetbuilder"].amount_wei
        );
        plan.sign_early(&ctx, &key, 56, nonce, 300_000, U256::ZERO, &data, price);
        // Hold both signer mailboxes. A regression that awaits either from a bare lane
        // will deadlock until the bounded timeout below.
        let mut releases = vec![];
        for rx in plan.signed.values_mut() {
            let (tx, blocked) = tokio::sync::watch::channel(None);
            releases.push((tx, std::mem::replace(rx, blocked)));
        }
        let manifest = tip_budget::scope(
            Some(budget),
            tip_variants::with_trade(&req, &parse, async {
                tip_variants::root_claim(&ctx, base.hash, wallet, nonce).await
            }),
        )
        .await
        .unwrap();
        let stats = Stats::default();
        let inspect = async {
            let bare = ready.iter().position(|r| r.ch.id == "blockrazor").unwrap();
            tokio::time::timeout(Duration::from_secs(3), async {
                while witnesses[bare].lock().unwrap().is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("bare HTTP never waits for a paying signer");
            assert!(
                witnesses
                    .iter()
                    .enumerate()
                    .all(|(i, w)| i == bare || w.lock().unwrap().is_empty())
            );
            for (tx, mut signer) in releases {
                let value = signer.wait_for(Option::is_some).await.unwrap().clone();
                tx.send_replace(value);
            }
        };
        let (res, ()) = tokio::join!(
            plan.dispatch(
                &ctx,
                &stats,
                &ready,
                &base.raw,
                1,
                Terms::default(),
                manifest
            ),
            inspect
        );
        assert_eq!(res.unwrap().0.accepted.len(), 3);
        let winner = if round == 0 { "club48" } else { "jetbuilder" };
        for (r, obs) in ready.iter().zip(&witnesses) {
            let tx = obs.lock().unwrap().pop().unwrap();
            assert_eq!(
                (tx.chain_id(), tx.nonce(), tx.to()),
                (Some(56), nonce, Some(router))
            );
            if r.ch.id == "blockrazor" {
                assert_eq!(
                    (*tx.tx_hash(), tx.value(), tx.input()),
                    (base.hash, U256::ZERO, &data)
                );
                continue;
            }
            let pay = plan.payments[r.ch.id];
            assert_ne!(*tx.tx_hash(), base.hash);
            assert_eq!(tx.value(), pay.amount_wei);
            let exact = crate::venues::bsc_dex::exec::ur_tip::with_payment(
                &data,
                wallet,
                U256::ZERO,
                U256::from(1u8),
                pay.recipient,
                pay.amount_wei,
            )
            .unwrap();
            assert_eq!(tx.input().as_ref(), exact.as_slice());
            if r.ch.id != winner {
                continue;
            }
            let restored = tip_variants::load(&ctx, *tx.tx_hash())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(restored.root, base.hash);
            assert_eq!(
                tip_variants::proof(&ctx, &restored)
                    .await
                    .unwrap()
                    .request
                    .deal_id,
                req.deal_id
            );
            let mut receipt: Receipt = serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/data/bsc_ur_tip/beldex-receipt.json"
            )))
            .unwrap();
            receipt.transaction_hash = Some(*tx.tx_hash());
            receipt.from = Some(wallet);
            receipt.to = Some(router);
            for _ in 0..2 {
                tip_variants::record(&ctx, &restored, &receipt, None)
                    .await
                    .unwrap();
            }
            let fact = tip_variants::recorded(&ctx, &restored)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(fact.included_hash, *tx.tx_hash());
            assert_eq!(
                fact.tip_native,
                crate::venues::bsc_dex::num::to_decimal(pay.amount_wei, 18).unwrap()
            );
            assert_eq!(fact.gas_native, receipt.gas_bnb().unwrap());
        }
        crate::venues::bsc_dex::wallet::queue_store::save_checked(
            &ctx,
            &crate::core::types::WalletQueueState::Free,
        )
        .await
        .unwrap();
    }
}
