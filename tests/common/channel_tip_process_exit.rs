//! Exit a separately running test process without dropping the Tokio runtime or SQLite.
//! Reopen the same WAL files in the parent before delivering either winning receipt.
use super::{COIN, WALLET, open_ctx, receipt, req};
use alloy_primitives::{Address, B256, U256};
use arb::gateway::tip_budget::{self, ProfitBudget};
use arb::venues::bsc_dex::exec::swap_ctx::SwapCtx;
use arb::venues::bsc_dex::send::tip_variants::{self, Variant};
use rust_decimal::Decimal;
use serde_json::json;
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

const PATH_VAR: &str = "ARB_TEST_CHANNEL_TIP_CRASH_DB";
const STAGE_VAR: &str = "ARB_TEST_CHANNEL_TIP_CRASH_STAGE";
const CRASH_CODE: i32 = 74;
const NONCE: u64 = 41;

#[tokio::test]
async fn child() {
    let Some(path) = std::env::var_os(PATH_VAR) else {
        return;
    };
    let dir = PathBuf::from(path);
    let ctx = open_ctx(&dir).await;
    ctx.settings
        .set(
            "dex.evm_chain_id",
            arb::settings::scope::Scope::Venue("bsc_dex".into()),
            Some(json!(56)),
            "test",
        )
        .await
        .unwrap();
    let account = ctx
        .settings
        .accounts()
        .add("w99", "test", "wallet.w99.key", "bsc_dex:w99", "test")
        .await
        .unwrap();
    let ctx = ctx.with_account(&account.id);
    let executor = Address::repeat_byte(5);
    let request = req();
    let proof = SwapCtx::swap(WALLET, (COIN, COIN), (18, 18), &[], Some(executor), None);
    let budget = ProfitBudget {
        planned_gross: None,
        rate_capacity_usdt: None,
        profit_usdt: Decimal::TEN,
        min_usdt: Decimal::ONE,
        native_usdt: Some(Decimal::from(600)),
        expires: Instant::now() + Duration::from_secs(30),
    };
    let root = B256::repeat_byte(1);
    let stage = std::env::var(STAGE_VAR).unwrap();
    let variant = Variant {
        hash: receipt().0,
        channel: "first".into(),
        executor,
        payee: Address::repeat_byte(4),
        value: U256::from(123u64),
        direct_router: false,
        planned_cost_usdt: None,
    };
    let inline = if stage.starts_with("inline") {
        vec![variant.clone()]
    } else {
        vec![]
    };
    let m = tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(&request, &proof, async {
            tip_variants::root_claim_inline(&ctx, root, WALLET, NONCE, Box::new(move || inline))
                .await
        }),
    )
    .await
    .unwrap();
    match stage.as_str() {
        "root" | "inline" | "inline_reject" => (),
        "aliases" => {
            tip_variants::append_batch(&ctx, &m, &[variant])
                .await
                .unwrap();
        }
        other => panic!("unexpected stage {other}"),
    }
    std::process::exit(CRASH_CODE);
}

#[tokio::test]
async fn process_exit_recovers_free_and_paid_winners_once() {
    let temp = std::env::temp_dir();
    for stage in ["root", "aliases", "inline", "inline_reject"] {
        let dir = temp.join(format!(
            "arb-channel-tip-exit-{}-{}-{stage}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "channel_tip_process_exit::child", "--nocapture"])
            .env(PATH_VAR, &dir)
            .env(STAGE_VAR, stage)
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(CRASH_CODE),
            "{}{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        if stage == "aliases" {
            // Previous releases stored reverse aliases but had no partial index.
            let old = rusqlite::Connection::open(dir.join("wallet_state.sqlite")).unwrap();
            old.execute_batch("DROP INDEX channel_swap_inline_pending")
                .unwrap();
        }
        let ctx = open_ctx(&dir).await.with_account("w99");
        let root = B256::repeat_byte(1);
        assert_eq!(
            tip_variants::owner_root(&ctx, WALLET, NONCE).await.unwrap(),
            Some(root)
        );
        let m = tip_variants::load(&ctx, root).await.unwrap().unwrap();
        let proof = tip_variants::proof(&ctx, &m).await.unwrap();
        assert_eq!(proof.request.deal_id, req().deal_id);
        assert_eq!(proof.native_usdt, Some(Decimal::from(600)));
        let queue =
            arb::storage::wallet_queue::load(ctx.journal.db(), &ctx.wallet().unwrap().queue_key)
                .await
                .unwrap()
                .unwrap();
        assert!(
            matches!(serde_json::from_str::<arb::core::types::WalletQueueState>(&queue).unwrap(),arb::core::types::WalletQueueState::Halted{hash:Some(h),nonce:Some(NONCE),..} if h==root)
        );

        let (paid_hash, mut r) = receipt();
        if stage == "inline_reject" {
            assert!(m.inline_pending);
            assert_eq!(
                tip_variants::load(&ctx, paid_hash).await.unwrap(),
                Some(m.clone())
            );
            assert!(tip_variants::release_owned_unsent(&ctx, &m).await.unwrap());
            assert!(tip_variants::load(&ctx, paid_hash).await.unwrap().is_none());
            assert!(tip_variants::load(&ctx, root).await.unwrap().is_none());
            continue;
        }
        let tip = if stage == "root" {
            assert!(tip_variants::load(&ctx, paid_hash).await.unwrap().is_none());
            assert_eq!(m.hashes(), vec![root]);
            r.transaction_hash = Some(root);
            Decimal::ZERO
        } else {
            assert_eq!(
                tip_variants::load(&ctx, paid_hash).await.unwrap(),
                Some(m.clone())
            );
            let mut log = serde_json::to_value(&r.logs[0]).unwrap();
            log["address"] = json!(Address::repeat_byte(5));
            log["topics"] = json!([
                alloy_primitives::keccak256(b"ChannelTipPaid(address,uint256)"),
                Address::repeat_byte(4).into_word()
            ]);
            log["data"] = json!(format!("0x{:064x}", 123));
            r.logs.push(serde_json::from_value(log).unwrap());
            Decimal::new(123, 18)
        };
        if stage == "inline" {
            assert!(m.inline_pending);
            // Simulate an inconsistent prior reverse index for the exact same paid hash.
            let id = format!("56/bsc_dex/{paid_hash:#x}");
            ctx.journal.db().wallet().write(move |conn| {
                conn.execute("INSERT INTO core_state(kind,id,body,updated_at) VALUES('channel_swap_alias',?1,'foreign','0')", [id])
            }).await.unwrap();
            assert!(tip_variants::load(&ctx, paid_hash).await.is_err());
            assert!(tip_variants::record(&ctx, &m, &r, None).await.is_err());
            assert!(tip_variants::recorded(&ctx, &m).await.unwrap().is_none());
            ctx.journal
                .db()
                .wallet()
                .write(|conn| {
                    conn.execute(
                        "DELETE FROM core_state WHERE kind='channel_swap_alias' AND body='foreign'",
                        [],
                    )
                })
                .await
                .unwrap();
            assert_eq!(
                tip_variants::load(&ctx, paid_hash).await.unwrap(),
                Some(m.clone())
            );
        }
        for _ in 0..2 {
            tip_variants::record(&ctx, &m, &r, None).await.unwrap();
        }
        let fact = tip_variants::recorded(&ctx, &m).await.unwrap().unwrap();
        assert_eq!(Some(fact.included_hash), r.transaction_hash);
        assert_eq!(fact.gas_native, r.gas_bnb().unwrap());
        assert_eq!(fact.tip_native, tip);
        let counts = ctx
            .journal
            .db()
            .wallet()
            .read(|conn| {
                let rows = "SELECT
                (SELECT COUNT(*) FROM core_state WHERE kind='channel_swap_cost_fact'),
                (SELECT COUNT(*) FROM core_state WHERE kind=?1)";
                conn.query_row(rows, [arb::core::channel_cost_recovery::PENDING], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                })
            })
            .await
            .unwrap();
        if stage == "inline" {
            let indexed = tip_variants::load(&ctx, paid_hash).await.unwrap().unwrap();
            assert!(!indexed.inline_pending);
            assert_eq!(indexed.root, root);
            assert_eq!(indexed.variants, m.variants);
        }
        assert_eq!(counts, (1, 1));
    }
}
