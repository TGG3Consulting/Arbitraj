//! Файл: venues/bsc_dex/exec/settlement_unsent_tests.rs
//! Что делает: тест снятия резерва денежного шага после отказа всех каналов (exec/settlement_unsent.rs): запись шага
//! с другим хешем не трогается; с этим хешем — уходит в архив попыток, ключ шага свободен для новой подписи; очередь,
//! не остановленная этой подписью, не трогается.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/data/base_settlement_target_buy.json (настоящие хеш и nonce транзакции Base),
//! hashflow/recovery_tests.rs (площадка base_dex на временной SQLite), gateway/settlement_intent.rs, wallet/nonce.rs.
//! Настройки: нет; сетевых запросов нет.

use super::settlement_unsent::release;
use crate::core::types::{Asset, ChainId, Side, TradeRequest, WalletQueueState};
use crate::gateway::{pending::PendingRef, settlement_intent as intent};
use crate::venues::bsc_dex::{hashflow::recovery_tests, wallet::nonce::Nonces};
use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;

#[tokio::test]
async fn rejected_by_all_channels_closes_only_its_own_step_record() {
    let row: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/data/base_settlement_target_buy.json"
    ))
    .unwrap();
    let hash: B256 = row["transaction_hash"].as_str().unwrap().parse().unwrap();
    let nonce =
        u64::from_str_radix(row["nonce"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
    let wallet: Address = row["from"].as_str().unwrap().parse().unwrap();
    let dir = recovery_tests::directory("settlement-unsent", 8453);
    let parts = recovery_tests::parts(&dir, 8453, wallet).await;
    let ctx = &parts.ctx;
    let db = ctx.journal.db();
    let req = TradeRequest {
        venue: ctx.venue(),
        asset: Asset {
            chain: Some(ChainId("base".into())),
            contract: Some(
                "0x4200000000000000000000000000000000000006"
                    .parse()
                    .unwrap(),
            ),
            ticker: "WETH".into(),
        },
        side: Side::Buy,
        qty: Decimal::ONE,
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: hash.to_string(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    };
    let step = format!("target-order/{hash}");
    let marker = PendingRef {
        nonce: Some(nonce),
        venue_ref: Some(hash.to_string()),
        ..Default::default()
    };
    let queue = Nonces::default().queue_ref();
    intent::scope(db, &step, intent::Request::Order(Box::new(req)), async {
        intent::before_send(&marker).await.unwrap();
        // Отказ по чужой подписи: запись шага остаётся.
        release(ctx, &queue, B256::repeat_byte(7), "отказ").await;
        assert!(intent::load(db, &step).await.unwrap().is_some());
        // Отказ по этой подписи: запись в архиве, ключ шага свободен, новая подпись регистрируется.
        release(ctx, &queue, hash, "отказ").await;
        assert!(intent::load(db, &step).await.unwrap().is_none());
        intent::before_send(&marker).await.unwrap();
    })
    .await;
    // Очередь не была остановлена этой подписью — не тронута.
    assert!(matches!(queue.state(), WalletQueueState::Free));
}
