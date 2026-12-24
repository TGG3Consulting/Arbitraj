//! Файл: core/exit_gap_late_tests.rs
//! Что делает: тест решения 609 — комиссия вывода из статуса, пришедшая после продажи, проходит весь фоновый путь
//! (transfer_chain_hash.rs sender_hash → transfer_chain_fee.rs → exit_gap_late.rs) и закрывает монету «по зачислению».
//! Биржа и кошелёк — синтетические, по контракту шлюза (withdraw_test_venue.rs): проверяется механизм, не ответ MEXC.
//! Кто вызывает: cargo test. От чего зависит: test_core.rs, withdraw_test_venue.rs.

use std::sync::Arc;

use chrono::Utc;
use serde_json::json;

use super::*;
use crate::core::settlement_unit::UnitRatio;
use crate::core::types::{Transfer, TransferStatus};
use crate::gateway::contract::VenueKind;
use crate::settings::scope::Scope;

use super::super::exit_gap::on_gap;
use super::super::transfer_chain_fee::Later;
use super::super::transfer_chain_hash::{Check, sender_hash};
use super::super::withdraw_test_venue::Sender;

/// Решение 609: PIG 09.11 (решение 247) — MEXC сообщает комиссию в статусе вывода, уже после продажи. Отправлено
/// 7453353189, зачислено 7065220091, перевод удержал 5 % — отсюда комиссия (в данных сделки её нет, число условное).
#[tokio::test]
async fn the_fee_from_the_withdrawal_status_closes_the_coin_after_the_sale() {
    let d = |s: &str| s.parse::<Decimal>().unwrap();
    let dir = std::env::temp_dir().join(format!("arb-late-609-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let core = super::super::test_core::open(&dir).await;
    let s = &core.inner.deps.settings;
    for (name, scope, value) in [
        ("guard.exit_gap_pct", Scope::Global, json!("0.9")),
        (
            "transfer.max_time_s",
            Scope::Venue("bsc_dex".into()),
            json!(60),
        ),
    ] {
        s.set(name, scope, Some(value), "тест").await.unwrap();
    }
    // (сделка, кому, комиссия в статусе, закрыта ли): комиссии нет; не в монете; получатель — биржа.
    for (i, kind, fee, closed) in [
        (1u8, VenueKind::Dex, Some("PIG"), true),
        (2, VenueKind::Dex, None, false),
        (3, VenueKind::Dex, Some("USDT"), false),
        (4, VenueKind::Cex, Some("PIG"), false),
    ] {
        let asset = Asset {
            chain: None,
            ticker: "PIG".into(),
            contract: Some(alloy_primitives::Address::repeat_byte(i)),
        };
        let (deal, to) = (format!("поздняя-609-{i}"), VenueId("bsc_dex".into()));
        let hash = format!("0x{}", "ab".repeat(32));
        let transfer = |venue: &str, amount: &str, status| Transfer {
            venue: VenueId(venue.into()),
            asset: asset.clone(),
            network: "BSC".into(),
            amount: d(amount),
            status,
            venue_ref: "1".into(),
            tx_hash: Some(hash.clone()),
            fee: None,
            updated_at: Utc::now(),
        };
        let sent = transfer("mexc", "7453353189", TransferStatus::Sent);
        let mut answer = sent.clone();
        let kind_fee = CostKind::WithdrawFee;
        answer.fee = fee.map(|coin| Cost::new(kind_fee, d("16279408"), coin, false));
        let mut from = Sender::new("mexc");
        from.answer = Some(answer);
        let mut wallet = Sender::new("bsc_dex");
        wallet.kind = kind;
        let tax = ExitTax {
            model_pct: d("4.0003"),
            real_pct: d("4.5002"),
            by_credit: false,
        };
        let gap = ExitGap {
            venue: to.clone(),
            asset: asset.clone(),
            deal_id: deal.clone(),
            model_usdt: d("102.101336"),
            real_usdt: d("100.8175"),
            model_tax_pct: d("4.0003"),
            tax: Some(tax),
        };
        on_gap(&core, gap).await;
        let note = || super::super::blacklist::manual(s, &asset, &[]).flatten();
        assert_eq!(note(), None, "{i}: до факта — движение цены");
        let later = Later {
            units: Some(UnitRatio::IDENTITY),
            asset: asset.clone(),
            net_from: "BSC".into(),
            qty: sent.amount,
            credited: transfer("bsc_dex", "7065220091", TransferStatus::Credited),
            wallet: Arc::new(wallet),
        };
        let check = Check {
            deal,
            from: from.venue.clone(),
            to,
            ticker: "PIG".into(),
            coin: super::super::coin_key::scope_id(&asset),
            created: sent.clone(),
            hash: hash.clone(),
            started: Utc::now(),
            gw: Arc::new(from),
            later: Some(later),
            first: None,
        };
        sender_hash(core.clone(), check).await;
        assert_eq!(note().is_some(), closed, "{i}: {:?}", note());
        if let Some(text) = note() {
            assert!(text.contains("по зачислению 5%"), "{text}");
        }
    }
}
