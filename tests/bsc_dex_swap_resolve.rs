//! Файл: tests/bsc_dex_swap_resolve.rs
//! Что проверяет: решение 231, дополнение (Тигран 08.11: «своп DEX по квитанции — восстанавливать итог полностью»),
//! без сети:
//! 1) итог по квитанции из «чем найти» (exec/swap_rebuild.rs) совпадает с обычным путём (exec/chain_tx.rs +
//!    exec/result.rs + пометка «по квотеру» + подпись исполнителя + причина «лучший из двух») — на НАСТОЯЩЕЙ квитанции
//!    BSC (tests/data/receipts_2026-10-25/responses.json, eth_getBlockReceipts блока 129702236, tx 0x6fa1…: с адреса
//!    0xb9e6… ушло 400 токена 0x63d1…, пришло 12 USDT). Кошелёк и стороны — взгляд теста на эту квитанцию (кошелёк =
//!    отправитель, продажа 0x63d1… за USDT); decimals 18/18 — параметр теста: сверяется равенство двух путей;
//! 2) квитанция со статусом 0 — SwapReverted (как обычный путь), с фактом транзакции «откат»;
//! 3) разрешение (approve) с неизвестным исходом — в блоке: SwapReverted с фактом разрешения, обмена не было;
//! 4) «чем найти»: контекст прикладывается только к OutcomeUnknown с фактом транзакции; чаевые из seed (exec/txs.rs)
//!    сохраняются; подпись и причина дописываются; контекст переживает JSON (ошибка хранится и передаётся ядром);
//!    без кошелька (KyberSwap, старые операции; бандл — решение 233, tests/bsc_dex_bundle_resolve.rs) — контекст неполный: выясняет человек.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{ctx, exec, send}, arb::gateway::{errors, pending}, настоящая SQLite во
//! временной папке (Ctx: тексты ошибок с площадкой).

use std::str::FromStr;

use alloy_primitives::{Address, B256, U64, address};
use rust_decimal::Decimal;
use serde_json::Value;
use tokio::sync::broadcast;

use arb::core::types::{
    Asset, ChainTx, SendMethod, Side, TradeRequest, TradeResult, TxOutcome, VenueId,
};
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::swap_ctx::{self, SwapCtx};
use arb::venues::bsc_dex::exec::{chain_tx, result, swap_rebuild, txs};
use arb::venues::bsc_dex::send::receipt::Receipt;
use arb::venues::bsc_dex::send::track_util::Tracked;

const RECEIPTS: &str = "tests/data/receipts_2026-10-25/responses.json";
/// Отправитель транзакции 0x6fa1… в записи — «кошелёк» теста.
const WALLET: Address = address!("0xb9e606aee813ad7e99670066185792ef4f7a027d");
/// Токен, ушедший с кошелька (Transfer на 0x0 в записи).
const COIN: Address = address!("0x63d1eacebb70bbbf0641e7c88e9099301bba3688");
/// USDT в сети BSC (Transfer на кошелёк в записи).
const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");
const DECS: (u8, u8) = (18, 18);

/// Квитанция tx 0x6fa1… из записи (results[2] — eth_getBlockReceipts блока 129702236). Паника — файла нет.
fn receipt() -> (B256, Receipt) {
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(RECEIPTS).unwrap()).unwrap();
    let r = rec["results"][2]["response"]["result"][1].clone();
    let hash = B256::from_str(r["transactionHash"].as_str().unwrap()).unwrap();
    (hash, serde_json::from_value(r).unwrap())
}

/// Окружение площадки (тексты ошибок). Настоящая SQLite во временной папке; сеть не нужна.
async fn ctx(tag: &str) -> Ctx {
    let d = std::env::temp_dir().join(format!("arb-swap-resolve-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    open_ctx(&d).await
}

async fn open_ctx(d: &std::path::Path) -> Ctx {
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    {
        let c = Ctx {
            raw: RawLog::start(d.join("raw"), settings.clone()),
            pace: Default::default(),
            failover: Default::default(),
            evm_chain: Default::default(),
            service: None,
            urgent: Default::default(),
            convert: false,
            universe: false,
            place: arb::venues::bsc_dex::ctx::Place::BSC,
            chains: Default::default(),
            account: None,
            index: Default::default(),
            settings,
            vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
            http: reqwest::Client::new(),
            journal,
        };
        // Решение 416: тикер газа площадки DEX — настройка (dex.gas_ticker).
        c.settings
            .set(
                "dex.gas_ticker",
                arb::settings::scope::Scope::Venue("bsc_dex".into()),
                Some(serde_json::json!("BNB")),
                "тест",
            )
            .await
            .unwrap();
        c
    }
}

/// Продажа 400 монет (как в записи).
fn req() -> TradeRequest {
    TradeRequest {
        venue: VenueId("bsc_dex".into()),
        asset: Asset {
            chain: None,
            ticker: "COIN".into(),
            contract: Some(COIN),
        },
        side: Side::Sell,
        qty: Decimal::new(400, 0),
        worst_price: arb::core::types::OwnPx::for_test(Decimal::new(1, 2)),
        deal_id: "20261108120000000COIN".into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Факт транзакции на момент ошибки «исход неизвестен» (exec/txs.rs: исход не установлен, квитанции нет).
fn unknown_chain(hash: B256) -> ChainTx {
    ChainTx {
        hash,
        nonce: 41,
        channels: vec!["48club".into()],
        method: SendMethod::Bundle,
        outcome: TxOutcome::Pending,
        block: None,
        gas_used: None,
        gas_bnb: None,
        tip_bnb: None,
        cancel_hash: None,
        cancel_gas_bnb: None,
        approve_gas_bnb: None,
        tip_hash: None,
        tip_gas_bnb: None,
    }
}

/// Обычный путь: тот же факт транзакции (chain_tx), разбор exec/result.rs, пометка, подпись, причина.
fn normal(ctx: &Ctx, hash: B256, r: Receipt, tip: Option<Decimal>) -> GatewayResult<TradeResult> {
    let outcome = if r.status == U64::from(1u8) {
        TxOutcome::Included
    } else {
        TxOutcome::Reverted
    };
    let t = Tracked {
        outcome,
        receipt: Some(r.clone()),
        cancel: None,
        unresolved: None,
    };
    let chain = chain_tx::chain_tx(hash, 41, vec!["48club".into()], SendMethod::Bundle, &t, tip);
    let d = txs::Done {
        chain,
        receipt: Some(r),
        cancel: None,
        tip_bnb: tip,
        cancels: Vec::new(),
    };
    let out = result::result(ctx, req(), d, WALLET, (COIN, USDT), DECS, &[]).map(|mut t| {
        t.executor = Some("— продажа по квотеру".into());
        t
    });
    swap_rebuild::tail(result::by(out, result::BY_DIRECT), Some("свой дешевле"))
}

/// Ошибка «исход неизвестен», как её отдаёт путь: seed с чаевыми (txs.rs) → контекст пути → подпись → причина.
fn failed(hash: B256, tip: Option<Decimal>) -> GatewayError {
    let chain = unknown_chain(hash);
    let e = GatewayError::new(ErrorCode::OutcomeUnknown, None, "исход неизвестен")
        .with_tx(chain.clone())
        .pending(swap_ctx::seed(&chain, tip));
    let sc = SwapCtx::swap(
        WALLET,
        (COIN, USDT),
        DECS,
        &[],
        None,
        Some("— продажа по квотеру".into()),
    );
    let e = swap_ctx::who(sc.attach(e), result::BY_DIRECT);
    swap_ctx::best_of(e, "свой дешевле")
}

/// Контекст из ошибки после JSON (как ядро хранит и передаёт GatewayError).
fn ctx_of(e: &GatewayError) -> SwapCtx {
    let back: GatewayError = serde_json::from_str(&serde_json::to_string(e).unwrap()).unwrap();
    SwapCtx::of(back.pending.as_deref().unwrap()).unwrap()
}

#[tokio::test]
async fn rebuilt_equals_normal_path() {
    let c = ctx("same").await;
    let (hash, r) = receipt();
    let tip = Some(Decimal::from_str("0.0001").unwrap());
    let sc = ctx_of(&failed(hash, tip));
    assert!(sc.complete());
    let want = normal(&c, hash, r.clone(), tip).unwrap();
    let got = swap_rebuild::rebuild(&c, req(), &sc, hash, r).unwrap();
    assert_eq!(got.status, want.status);
    assert_eq!(got.filled_qty, want.filled_qty);
    assert_eq!(got.filled_qty, Decimal::new(400, 0));
    assert_eq!(got.avg_price, want.avg_price);
    assert_eq!(got.avg_price, Decimal::from_str("0.03").unwrap());
    assert_eq!(got.fees, want.fees);
    assert_eq!(got.venue_ref, want.venue_ref);
    assert_eq!(got.executor, want.executor);
    assert_eq!(
        got.executor.as_deref(),
        Some("свой сборщик: прямой; — продажа по квотеру; лучший из двух: свой дешевле")
    );
    let (g, w) = (got.chain.unwrap(), want.chain.unwrap());
    assert_eq!(
        serde_json::to_value(&g).unwrap(),
        serde_json::to_value(&w).unwrap()
    );
    assert_eq!(g.outcome, TxOutcome::Included);
    assert_eq!(
        g.tip_bnb, None,
        "the swap receipt cannot prove a separate payment"
    );
    assert_eq!(g.block, Some(129702236));
}

#[tokio::test]
async fn reverted_receipt_is_swap_reverted() {
    let c = ctx("revert").await;
    let (hash, mut r) = receipt();
    r.status = U64::from(0u8);
    let sc = ctx_of(&failed(hash, None));
    let want = normal(&c, hash, r.clone(), None).unwrap_err();
    let got = swap_rebuild::rebuild(&c, req(), &sc, hash, r).unwrap_err();
    assert_eq!(got.code, ErrorCode::SwapReverted);
    assert_eq!(got.code, want.code);
    assert_eq!(got.message, want.message);
    // Решение 671: откат обмена доказан — и на живом пути, и при позднем выяснении.
    assert!(got.is_reverted() && want.is_reverted());
    assert_eq!(got.tx.unwrap().outcome, TxOutcome::Reverted);
}

#[tokio::test]
async fn approve_in_block_means_no_swap() {
    let c = ctx("approve").await;
    let (hash, r) = receipt();
    let chain = unknown_chain(hash);
    let e = GatewayError::new(
        ErrorCode::OutcomeUnknown,
        None,
        "исход разрешения неизвестен",
    )
    .with_tx(chain.clone())
    .pending(swap_ctx::seed(&chain, None));
    let e = swap_ctx::who(swap_ctx::approve(e), result::BY_SMART);
    let sc = ctx_of(&e);
    assert!(sc.approve && sc.complete());
    let mut failed = r.clone();
    failed.status = U64::from(0u8);
    let got = swap_rebuild::rebuild(&c, req(), &sc, hash, failed).unwrap_err();
    // Решение 671: откатилось разрешение, а не продажа.
    assert!(got.code == ErrorCode::SwapReverted && !got.is_reverted());
    assert_eq!(got.tx.unwrap().outcome, TxOutcome::Reverted);
    let got = swap_rebuild::rebuild(&c, req(), &sc, hash, r).unwrap_err();
    assert_eq!(got.code, ErrorCode::SwapReverted);
    assert!(
        got.message
            .starts_with("[свой сборщик: умный] Разрешение (approve)")
    );
    assert!(got.message.contains("обмен после него не отправлялся"));
    let tx = got.tx.unwrap();
    assert_eq!(tx.outcome, TxOutcome::Included);
    assert!(tx.gas_bnb.is_some());
}

#[test]
fn attach_only_outcome_unknown_with_tx() {
    let hash = B256::repeat_byte(7);
    let chain = unknown_chain(hash);
    let sc = SwapCtx::swap(WALLET, (COIN, USDT), DECS, &[], None, None);
    // Другой код — не трогается.
    let rej =
        sc.attach(GatewayError::new(ErrorCode::SwapReverted, None, "откат").with_tx(chain.clone()));
    assert!(rej.pending.is_none());
    // Без факта транзакции — не трогается.
    let bare = sc.attach(GatewayError::new(
        ErrorCode::OutcomeUnknown,
        None,
        "нет факта",
    ));
    assert!(bare.pending.is_none());
    // Чаевые seed сохраняются, хеш и nonce — из факта.
    let tip = Some(Decimal::new(5, 4));
    let e = GatewayError::new(ErrorCode::OutcomeUnknown, None, "x")
        .with_tx(chain.clone())
        .pending(swap_ctx::seed(&chain, tip));
    let e = sc.attach(e);
    let p = e.pending.as_deref().unwrap();
    assert_eq!(p.venue_ref.as_deref(), Some(hash.to_string().as_str()));
    assert_eq!(p.nonce, Some(41));
    let got = SwapCtx::of(p).unwrap();
    assert_eq!(
        got.tip_bnb, tip,
        "pending stores the signed amount for receipt reconciliation"
    );
    assert_eq!(got.wallet, Some(WALLET));
    assert!(got.complete());
}

#[test]
fn no_wallet_context_is_incomplete() {
    // KyberSwap / старая операция: в «чем найти» только seed (или подпись) — выясняет человек.
    let chain = unknown_chain(B256::repeat_byte(9));
    let e = GatewayError::new(ErrorCode::OutcomeUnknown, None, "x")
        .with_tx(chain.clone())
        .pending(swap_ctx::seed(&chain, None));
    let e = swap_ctx::who(e, result::BY_BUNDLE);
    assert!(!ctx_of(&e).complete());
    let old = arb::gateway::pending::PendingRef {
        venue_ref: Some("0xabc".into()),
        nonce: Some(1),
        ..Default::default()
    };
    assert!(SwapCtx::of(&old).is_none());
}

#[tokio::test]
async fn channel_variants_recover_signed_winner_from_durable_commitments() {
    use alloy_primitives::U256;
    use arb::gateway::tip_budget::{self, ProfitBudget};
    use arb::venues::bsc_dex::send::tip_variants::{self, Variant};
    use serde_json::json;
    let ctx = ctx("channel-variants").await;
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
    let root = B256::repeat_byte(1);
    let (hash, mut receipt) = receipt();
    let payee = Address::repeat_byte(4);
    let executor = Address::repeat_byte(5);
    let req = req();
    let proof = SwapCtx::swap(WALLET, (COIN, COIN), (18, 18), &[], Some(executor), None);
    let budget = ProfitBudget {
        planned_gross: None,
        rate_capacity_usdt: None,
        profit_usdt: Decimal::new(10, 0),
        min_usdt: Decimal::ONE,
        native_usdt: Some(Decimal::from(600)),
        expires: std::time::Instant::now() + std::time::Duration::from_secs(10),
    };
    let mut variant = Variant {
        hash,
        channel: "first".into(),
        executor,
        payee,
        value: U256::from(123u64),
        direct_router: false,
        planned_cost_usdt: None,
    };
    let mut invalid = variant.clone();
    invalid.value = U256::ZERO;
    let failed = tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(
            &req,
            &proof,
            tip_variants::begin_reserved_with(
                &ctx,
                root,
                WALLET,
                41,
                vec![variant.clone(), invalid],
            ),
        ),
    )
    .await;
    assert!(failed.is_err());
    assert!(
        tip_variants::owner_root(&ctx, WALLET, 41)
            .await
            .unwrap()
            .is_none()
    );
    assert!(tip_variants::load(&ctx, root).await.unwrap().is_none());
    assert!(tip_variants::load(&ctx, hash).await.unwrap().is_none());
    let m = tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(
            &req,
            &proof,
            tip_variants::begin_reserved_with(&ctx, root, WALLET, 41, vec![variant.clone()]),
        ),
    )
    .await
    .unwrap();
    let queue_key = ctx.wallet().unwrap().queue_key;
    let queue = || arb::storage::wallet_queue::load(ctx.journal.db(), &queue_key);
    let stored: arb::core::types::WalletQueueState =
        serde_json::from_str(&queue().await.unwrap().unwrap()).unwrap();
    assert!(
        matches!(stored, arb::core::types::WalletQueueState::Halted{nonce:Some(41),hash:Some(h),..} if h==root)
    );
    assert!(m.variants.contains(&variant));
    variant.channel = "second".into();
    tip_variants::append(&ctx, &m, &variant).await.unwrap();
    let m = tip_variants::load(&ctx, hash).await.unwrap().unwrap();
    assert_eq!(
        tip_variants::load(&ctx, root).await.unwrap(),
        Some(m.clone())
    );
    assert_eq!(m.hashes(), vec![root, hash]);
    assert_eq!(m.channels(hash), vec!["first", "second"]);
    // Equal signed bytes cannot be persisted with two different proof mechanisms.
    let conflicting_proof = Variant {
        channel: "third".into(),
        direct_router: true,
        ..variant.clone()
    };
    assert!(tip_variants::append(&ctx, &m, &conflicting_proof).await.is_err());
    assert_eq!(tip_variants::load(&ctx, hash).await.unwrap(), Some(m.clone()));
    assert_eq!(
        tip_variants::proof(&ctx, &m).await.unwrap().request.deal_id,
        req.deal_id
    );
    let mut fact = unknown_chain(root);
    assert!(m.apply(&receipt, &mut fact).is_err());
    let mut log = serde_json::to_value(&receipt.logs[0]).unwrap();
    let payment = json!({"address":executor,"topics":[alloy_primitives::keccak256(b"ChannelTipPaid(address,uint256)"),payee.into_word()],"data":format!("0x{:064x}",123)});
    log.as_object_mut()
        .unwrap()
        .extend(payment.as_object().unwrap().clone());
    receipt.logs.push(serde_json::from_value(log).unwrap());
    m.apply(&receipt, &mut fact).unwrap();
    assert_eq!(fact.hash, hash);
    assert_eq!(fact.tip_bnb, Some(Decimal::new(123, 18)));
    assert_eq!(fact.tip_gas_bnb, None);
    let paid_receipt = receipt.clone();
    let duplicate = receipt.logs.last().unwrap().clone();
    receipt.logs.push(duplicate);
    assert!(m.apply(&receipt, &mut fact).is_err());
    receipt.logs.pop();
    receipt.status = alloy_primitives::U64::from(0u8);
    m.apply(&receipt, &mut fact).unwrap();
    assert_eq!(fact.tip_bnb, None);
    receipt.status = alloy_primitives::U64::from(1u8);
    receipt.transaction_hash = Some(root);
    receipt.logs.clear();
    m.apply(&receipt, &mut fact).unwrap();
    assert_eq!((fact.hash, fact.tip_bnb), (root, None));
    assert_eq!(
        tip_variants::owner_root(&ctx, WALLET, 41).await.unwrap(),
        Some(root)
    );
    assert_eq!(
        tip_budget::scope(
            Some(budget),
            tip_variants::with_trade(
                &req,
                &proof,
                tip_variants::begin_reserved(&ctx, root, WALLET, 41)
            )
        )
        .await
        .unwrap_err()
        .code,
        ErrorCode::OutcomeUnknown
    );
    let another_root = B256::repeat_byte(88);
    let conflict = tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(
            &req,
            &proof,
            tip_variants::begin_reserved(&ctx, another_root, WALLET, 41),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::NonceConflict);
    let foreign_req = TradeRequest {
        deal_id: "other-deal".into(),
        ..req.clone()
    };
    let conflict = tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(
            &foreign_req,
            &proof,
            tip_variants::begin_reserved(&ctx, root, WALLET, 41),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::NonceConflict);
    assert!(tip_variants::release_owned_unsent(&ctx, &m).await.unwrap());
    assert_eq!(
        serde_json::from_str::<arb::core::types::WalletQueueState>(
            &queue().await.unwrap().unwrap()
        )
        .unwrap(),
        arb::core::types::WalletQueueState::Free
    );
    let next = tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(
            &foreign_req,
            &proof,
            tip_variants::begin_reserved(&ctx, another_root, WALLET, 41),
        ),
    )
    .await
    .unwrap();
    assert!(!tip_variants::release_owned_unsent(&ctx, &m).await.unwrap());
    assert_eq!(
        tip_budget::scope(
            Some(budget),
            tip_variants::with_trade(
                &req,
                &proof,
                tip_variants::begin_reserved(&ctx, root, WALLET, 41)
            )
        )
        .await
        .unwrap_err()
        .code,
        ErrorCode::NonceConflict
    );
    assert_eq!(next.root, another_root);
    tip_variants::release_unsent(&ctx, &next).await.unwrap();
    let reused = tip_budget::scope(
        Some(budget),
        tip_variants::with_trade(
            &foreign_req,
            &proof,
            tip_variants::begin_reserved(&ctx, root, WALLET, 41),
        ),
    )
    .await
    .unwrap();
    assert!(reused.generation > m.generation);
    assert!(!tip_variants::release_owned_unsent(&ctx, &m).await.unwrap());
    assert!(
        tip_budget::scope(
            Some(budget),
            tip_variants::with_trade(
                &req,
                &proof,
                tip_variants::begin_reserved(&ctx, another_root, WALLET, 41)
            )
        )
        .await
        .is_err()
    );
    let clean = Variant {
        hash: B256::repeat_byte(202),
        channel: "clean".into(),
        ..variant.clone()
    };
    let invalid = Variant {
        hash: B256::repeat_byte(203),
        payee: Address::ZERO,
        ..variant.clone()
    };
    assert!(
        tip_variants::append_batch(&ctx, &reused, &[clean.clone(), invalid])
            .await
            .is_err()
    );
    assert!(
        tip_variants::load(&ctx, clean.hash)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        tip_variants::load(&ctx, root)
            .await
            .unwrap()
            .unwrap()
            .variants
            .is_empty()
    );
    assert!(
        tip_variants::append_batch(&ctx, &m, std::slice::from_ref(&clean))
            .await
            .is_err()
    );
    tip_variants::append(&ctx, &reused, &variant).await.unwrap();
    let winner = tip_variants::load(&ctx, root).await.unwrap().unwrap();
    tip_variants::record(&ctx, &winner, &paid_receipt, None)
        .await
        .unwrap();
    tip_variants::record(&ctx, &winner, &paid_receipt, None)
        .await
        .unwrap();
    let saved = tip_variants::recorded(&ctx, &winner)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.included_hash, hash);
    assert_eq!(saved.tip_native, Decimal::new(123, 18));
    assert_eq!(saved.gas_native, paid_receipt.gas_bnb().unwrap());
    let mut reorg = paid_receipt.clone();
    reorg.block_hash = Some(B256::repeat_byte(98));
    assert_eq!(
        tip_variants::record(&ctx, &winner, &reorg, None)
            .await
            .unwrap_err()
            .code,
        ErrorCode::OutcomeUnknown
    );
    assert!(tip_variants::release_unsent(&ctx, &winner).await.is_err());
    let foreign = Variant {
        payee: Address::ZERO,
        ..variant
    };
    assert!(tip_variants::append(&ctx, &m, &foreign).await.is_err());
}

#[path = "common/channel_tip_process_exit.rs"]
mod channel_tip_process_exit;
