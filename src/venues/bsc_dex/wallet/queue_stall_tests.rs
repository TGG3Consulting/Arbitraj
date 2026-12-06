//! Файл: venues/bsc_dex/wallet/queue_stall_tests.rs
//! Что делает: тесты памяти застревания (wallet/queue_stall.rs) на записи инцидента 04.12.2026
//! (tests/data/bsc_queue_incident_2026-12-04/txs.jsonl): продажа 0xa103fc1f… (nonce 5473), отмена 0x857881d9…
//! по 140 492 800 wei вошла в блок 137460756. Цена исходной в записи нет — у неё взята цена первой записанной отмены
//! nonce 5473 (112 000 000 wei, spec-Q §2.6); проверяется только вошедшая отмена.
//! Кто вызывает: cargo test.
//! От чего зависит: wallet/queue_stall.rs.

use alloy_primitives::{B256, U256};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use std::str::FromStr;

use super::*;

fn h(s: &str) -> B256 {
    s.parse().unwrap()
}

fn t(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}

const SELL: &str = "0xa103fc1ffdf2738599c551e99c027a0037b39955e87800803cb494e5042cfe6f";
const CANCEL: &str = "0x857881d937c15a8ef883daea1c5bc60e2b396ce7285aaad21765d8ea5466adab";

/// Открытие → отмена → квитанция отмены: Resolved{Cancel, №1, 0.1404928 gwei, блок, 20 с}.
#[test]
fn cancel_landed_5473() {
    let slot = StallSlot::default();
    let o = Origin {
        since: t("2026-12-04T22:40:31.649389603Z"),
        nonce: 5473,
        op: "продажа",
        hash: h(SELL),
        price_wei: U256::from(112_000_000u64),
        aliases: vec![],
    };
    let s = open(&slot, o, 137460750);
    assert_eq!((s.attempt, s.attempt_no), (AttemptKind::Original, 0));
    let s = push(
        &slot,
        h(CANCEL),
        AttemptKind::Cancel,
        U256::from(140_492_800u64),
        137460751,
    )
    .unwrap();
    assert_eq!((s.attempt, s.attempt_no), (AttemptKind::Cancel, 1));
    assert_eq!(s.gwei, Decimal::from_str("0.1404928").unwrap());
    let mem = slot.lock().unwrap().clone().unwrap();
    let r = resolved(
        &mem,
        End::Landed(h(CANCEL), 137460756),
        t("2026-12-04T22:40:52.122Z"),
    );
    assert_eq!(r.by, ResolvedBy::Cancel);
    assert_eq!(r.landed_no, Some(1));
    assert_eq!(r.landed_gwei, Some(Decimal::from_str("0.1404928").unwrap()));
    assert_eq!(
        (r.block, r.nonce, r.attempt_no, r.after_s),
        (Some(137460756), 5473, 1, 20)
    );
}

/// Вошла не наша попытка — Foreign с хешем; снятие вручную — Manual с источником; повторное закрытие — None.
#[test]
fn foreign_and_manual() {
    let slot = StallSlot::default();
    let o = |since| Origin {
        since,
        nonce: 5473,
        op: "продажа",
        hash: h(SELL),
        price_wei: U256::ZERO,
        aliases: vec![],
    };
    open(&slot, o(t("2026-12-04T22:40:31Z")), 1);
    let r = resolve(&slot, End::Landed(h(CANCEL), 137460756)).unwrap();
    assert_eq!(
        (r.by, r.hash, r.landed_no),
        (ResolvedBy::Foreign, Some(h(CANCEL)), None)
    );
    assert!(resolve(&slot, End::Manual("x".into())).is_none());
    open(&slot, o(t("2026-12-04T22:40:31Z")), 1);
    let r = resolve(&slot, End::Manual("Telegram".into())).unwrap();
    assert_eq!(
        (r.by, r.by_who.as_deref()),
        (ResolvedBy::Manual, Some("Telegram"))
    );
}
