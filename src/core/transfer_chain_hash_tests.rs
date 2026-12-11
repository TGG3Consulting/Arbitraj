//! Файл: core/transfer_chain_hash_tests.rs
//! Что делает: тесты фоновой сверки хеша вывода (transfer_chain_hash.rs):
//! - пустой или другой хеш не подтверждает вывод (перенесено из transfer_chain.rs без изменений);
//! - решение 516, тест 7: поздний ответ «отклонён» после зачисления по блокчейну — Level::Error «вывод отклонён после
//!   принятия» и в ветке первого ответа из начатого запроса (задача из гонки), и в обычном опросе. Отправитель —
//!   синтетическая биржа по контракту шлюза (settlement_steps_test_venue.rs, Later::Rejected — без хеша); вывод —
//!   запись истории Binance QNTB 11.12.2026, срок transfer.max_time_s [bsc_dex] — из настроек сервера того дня
//!   (tests/data/credit_race_2026-12-11/). Отмены статусом (Cancelled) и отказа с хешем у шаблонной биржи нет — тот же
//!   код ветки (matches! Rejected | Cancelled), отдельного теста нет.
//! Кто вызывает: cargo test. От чего зависит: test_core.rs, settlement_steps_test_venue.rs, transfer_pending.rs.

use super::*;
use crate::core::types::Asset;
use crate::settings::scope::Scope;
use rust_decimal::Decimal;
use serde_json::Value;

#[path = "settlement_steps_test_venue.rs"]
#[allow(dead_code)]
mod venue;

#[test]
fn a_different_or_empty_hash_cannot_confirm_the_deferred_withdrawal_fee() {
    let record: Value = serde_json::from_str(include_str!(
        "../../tests/data/poloniex_withdraw_alias_2026-11-23/ledger.json"
    ))
    .unwrap();
    let sender = record["sent"]["tx_hash"].as_str().unwrap();
    let credited = record["credited"]["tx_hash"].as_str().unwrap();
    assert!(confirmed_hash(sender, credited));
    assert!(!confirmed_hash(
        sender,
        record["sent"]["venue_ref"].as_str().unwrap()
    ));
    assert!(!confirmed_hash("", ""));
}

/// Принятый вывод QNTB‑1 из записанного ответа истории Binance (14:31:06, status 4).
fn created(gw: &VenueId) -> (Transfer, String) {
    let line =
        include_str!("../../tests/data/credit_race_2026-12-11/binance_withdraw_history.jsonl")
            .lines()
            .next()
            .unwrap();
    let row: Value = serde_json::from_str(line).unwrap();
    let rec: Value = serde_json::from_str::<Value>(row["m"].as_str().unwrap()).unwrap()[0].clone();
    let receipt: Value = serde_json::from_str(
        include_str!("../../tests/data/credit_race_2026-12-11/bsc_dex_receipts.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let t = Transfer {
        venue: gw.clone(),
        asset: Asset {
            chain: None,
            ticker: rec["coin"].as_str().unwrap().into(),
            contract: None,
        },
        network: rec["network"].as_str().unwrap().into(),
        amount: rec["amount"].as_str().unwrap().parse::<Decimal>().unwrap(),
        status: TransferStatus::Pending,
        venue_ref: rec["id"].as_str().unwrap().into(),
        tx_hash: None,
        fee: None,
        updated_at: Utc::now(),
    };
    (t, receipt["hash"].as_str().unwrap().to_string())
}

/// Строки Error core.transfer_chain «отклонён после принятия».
async fn rejected_rows(core: &Core) -> usize {
    let rows = core.inner.deps.journal.list(100, None).await.unwrap();
    rows.iter()
        .filter(|r| r.kind == "core.transfer_chain" && r.level == Level::Error)
        .filter(|r| r.message.contains("вывод отклонён после принятия"))
        .count()
}

#[tokio::test]
async fn late_rejected_status_after_chain_credit_is_an_error() {
    let dir = std::env::temp_dir().join(format!(
        "arb-chain-hash-516-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let core = super::super::test_core::open(&dir).await;
    let rows: Value = serde_json::from_str(include_str!(
        "../../tests/data/credit_race_2026-12-11/settings.json"
    ))
    .unwrap();
    let max = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "transfer.max_time_s")
        .unwrap();
    let s = &core.inner.deps.settings;
    s.set(
        "transfer.max_time_s",
        Scope::Venue("bsc_dex".into()),
        Some(max["value"].clone()),
        "тест",
    )
    .await
    .unwrap();
    let sender = Arc::new(venue::Sender::new(
        "binance",
        venue::Post::Accepted,
        venue::Later::Rejected,
    ));
    let gw: Arc<dyn Venue> = sender.clone();
    for handed in [true, false] {
        let (created, hash) = created(&sender.venue);
        let first = handed.then(|| {
            tokio::spawn(super::super::transfer_pending::Pending::new(
                gw.clone(),
                created.clone(),
            ))
        });
        let check = Check {
            deal: "20261211143055128QNTB".into(),
            from: sender.venue.clone(),
            to: VenueId("bsc_dex".into()),
            ticker: created.asset.ticker.clone(),
            coin: created.asset.ticker.clone(),
            created,
            hash,
            started: Utc::now(),
            gw: gw.clone(),
            later: None,
            first,
        };
        let before = rejected_rows(&core).await;
        sender_hash(core.clone(), check).await;
        assert_eq!(
            rejected_rows(&core).await,
            before + 1,
            "первый из задачи: {handed}"
        );
    }
}
