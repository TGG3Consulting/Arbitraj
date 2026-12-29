//! Cancellation at either side of the root COMMIT, and a restart after handoff to transport.
use super::*;
use crate::{
    core::types::{Asset, Side, TradeRequest},
    gateway::tip_budget::{self, ProfitBudget},
    secrets::crypto::KdfParams,
    settings::scope::Scope,
    venues::bsc_dex::{exec::swap_ctx::SwapCtx, settings_epoch, wallet::nonce::Nonces},
};
use rust_decimal::Decimal;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

async fn context() -> Ctx {
    let ctx = settings_epoch::tests::ctx("early-root-cancel")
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
    let kdf = KdfParams {
        memory_kib: 64,
        iterations: 1,
        parallelism: 1,
    };
    ctx.vault
        .create(Zeroizing::new("fixture".into()), kdf)
        .await
        .unwrap();
    ctx.vault
        .change(
            Zeroizing::new("fixture".into()),
            "wallet.bench.key",
            Some(Zeroizing::new(
                "4646464646464646464646464646464646464646464646464646464646464646".into(),
            )),
            kdf,
        )
        .await
        .unwrap();
    ctx.settings
        .set(
            "dex.evm_chain_id",
            Scope::Venue("bsc_dex".into()),
            Some(serde_json::json!(56)),
            "test",
        )
        .await
        .unwrap();
    ctx
}

async fn start(ctx: &Ctx, slot: &Slot, root: B256) -> Claim {
    let budget = ProfitBudget {
        profit_usdt: Decimal::TEN,
        min_usdt: Decimal::ZERO,
        planned_gross: None,
        native_usdt: Some(Decimal::ONE),
        rate_capacity_usdt: None,
        expires: Instant::now() + Duration::from_secs(10),
    };
    let req = TradeRequest {
        venue: ctx.venue(),
        asset: Asset {
            chain: None,
            ticker: "X".into(),
            contract: None,
        },
        side: Side::Sell,
        qty: Decimal::ONE,
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: "cancel-test".into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    };
    let parse = SwapCtx {
        wallet: Some(slot.from),
        ..Default::default()
    };
    tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(&req, &parse, async {
            Claim::start(ctx, slot, root, 17, Box::new(Vec::new))
        }),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_before_and_after_root_commit_releases_only_unsent() {
    let ctx = context().await;
    let queue = Nonces::default();
    let slot = queue.acquire(&ctx).await.unwrap();
    let wallet = slot.from;
    let db = ctx.journal.db().clone();
    let (locked, entered) = oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let gate = tokio::spawn(async move {
        db.wallet()
            .write(move |_| {
                let _ = locked.send(());
                held.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            })
            .await
            .unwrap()
    });
    entered.await.unwrap();
    let guard = start(&ctx, &slot, B256::repeat_byte(1)).await;
    drop(guard);
    drop(slot);
    // The detached SQLite writer still owns a real wallet mutex even after the caller is gone.
    assert!(
        tokio::time::timeout(Duration::from_millis(10), queue.acquire(&ctx))
            .await
            .is_err()
    );
    release.send(()).unwrap();
    gate.await.unwrap();
    let slot = tokio::time::timeout(Duration::from_secs(5), queue.acquire(&ctx))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        tip_variants::owner_root(&ctx, wallet, 17).await.unwrap(),
        None
    );

    let mut prepared = start(&ctx, &slot, B256::repeat_byte(2)).await;
    assert!(
        prepared
            .ready(&ctx)
            .await
            .unwrap()
            .unwrap()
            .variants
            .is_empty()
    );
    assert_eq!(
        tip_variants::owner_root(&ctx, wallet, 17).await.unwrap(),
        Some(B256::repeat_byte(2))
    );
    prepared
        .transport(async {
            assert!(root_transport_active());
            tokio::task::yield_now().await;
            // Quote/probe/preparation completed without passing any signed request to HTTP.
        })
        .await;
    drop(slot);
    let slot = tokio::time::timeout(Duration::from_secs(5), queue.acquire(&ctx))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        tip_variants::owner_root(&ctx, wallet, 17).await.unwrap(),
        None
    );

    let root = B256::repeat_byte(3);
    let mut on_wire = start(&ctx, &slot, root).await;
    on_wire.ready(&ctx).await.unwrap().unwrap();
    on_wire
        .transport(async {
            before_post(&ctx).unwrap();
            before_post(&ctx).unwrap();
        })
        .await;
    drop(slot);
    let restarted = Nonces::default();
    assert!(matches!(restarted.acquire(&ctx).await,Err(e) if e.code==ErrorCode::QueueHalted));
    assert_eq!(
        tip_variants::owner_root(&ctx, wallet, 17).await.unwrap(),
        Some(root)
    );
}
