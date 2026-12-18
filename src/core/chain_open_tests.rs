//! Тесты реестра 524 (chain_open.rs) на записанных данных: сделка DOS 04.12.2026 (tests/data/restart_filled_2026-12-04/
//! deal_DOS.json — вывод mexc → bsc_dex засчитан по блокчейну, хеши вывода и зачисления совпали) и количества перегонов
//! ZIG из журнала 14.12.2026 (3300, 2114.29). Т3 — открытие, Drop, поколение, срок; Т5 — ID своего вывода, который
//! возврат передаёт в before_return (credit_return_base.rs returning: sent.venue_ref), равен ключу записи, открытой
//! в finish по ответу биржи created (transfer_chain.rs: sent = created.clone(), меняются только tx_hash и status).

use super::*;
use crate::core::types::{Asset, TransferStatus};

fn dos() -> (Transfer, Transfer) {
    let raw = std::fs::read_to_string("tests/data/restart_filled_2026-12-04/deal_DOS.json").unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let t: Vec<Transfer> = serde_json::from_value(v["transfers"].clone()).unwrap();
    (t[0].clone(), t[1].clone())
}

fn far() -> (tokio::time::Instant, DateTime<Utc>) {
    (tokio::time::Instant::now() + Duration::from_secs(3600), Utc::now())
}

#[tokio::test(start_paused = true)]
async fn t5_own_withdrawal_skipped_by_returning_id() {
    let (sent, received) = dos();
    let mexc = VenueId("mexc".into());
    let dex = VenueId("bsc_dex".into());
    let a: Asset = sent.asset.clone();
    // Ответ биржи на вывод до finish: тот же перевод без хеша и со статусом Pending (transfer_chain.rs: sent — его клон).
    let mut created = sent.clone();
    created.tx_hash = None;
    created.status = TransferStatus::Pending;
    let coin = crate::core::coin_account::key(&mexc, &a);
    let (u, uu) = far();
    let _o = open(&mexc, coin.clone(), "20261204224033805DOS", &created, created.amount, "DOS", u, uu);
    // ID, который returning отдаёт в before_return (transfers.rs: before_return(…, id)).
    assert!(super::super::credit_base::previous(&sent, &received, &dex, &mexc, &a));
    let id = sent.venue_ref.clone();
    assert_eq!(id, ref_of(&created, "20261204224033805DOS", created.amount));
    assert!(on(&mexc, &coin, Some(&id)).is_empty());
    assert_eq!(on(&mexc, &coin, None).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn t3_two_entries_drop_gen_and_deadline() {
    let (sent, _) = dos();
    let v = VenueId("mexc-t3".into());
    let coin = crate::core::coin_account::key(&v, &sent.asset);
    let mut a = sent.clone();
    a.venue_ref = String::new();
    let mut b = a.clone();
    a.amount = Decimal::new(3300, 0);
    b.amount = Decimal::new(211429, 2);
    let (u, uu) = far();
    let oa = open(&v, coin.clone(), "ZIG-1", &a, a.amount, "ZIG", u, uu);
    let ob = open(&v, coin.clone(), "ZIG-2", &b, b.amount, "ZIG", u, uu);
    assert_eq!(on(&v, &coin, None).len(), 2);
    drop(ob);
    let left = on(&v, &coin, None);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].venue_ref, "ZIG-1:3300");
    // Повторное открытие того же ключа: Drop прежнего держателя новую запись не снимает.
    let oa2 = open(&v, coin.clone(), "ZIG-1", &a, a.amount, "ZIG", u, uu);
    drop(oa);
    assert_eq!(on(&v, &coin, None).len(), 1);
    drop(oa2);
    assert!(on(&v, &coin, None).is_empty());
    // Срок истёк — запись не видна, даже если держатель жив.
    let soon = tokio::time::Instant::now() + Duration::from_secs(1);
    let _oc = open(&v, coin.clone(), "ZIG-1", &a, a.amount, "ZIG", soon, uu);
    assert_eq!(on(&v, &coin, None).len(), 1);
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(on(&v, &coin, None).is_empty());
}

#[tokio::test(start_paused = true)]
async fn t3_holder_panic_releases_entry() {
    let (sent, _) = dos();
    let v = VenueId("mexc-t3p".into());
    let coin = crate::core::coin_account::key(&v, &sent.asset);
    let (u, uu) = far();
    let o = open(&v, coin.clone(), "DOS", &sent, sent.amount, "DOS", u, uu);
    let h = tokio::spawn(async move {
        let _o = o;
        panic!("держатель упал");
    });
    assert!(h.await.is_err());
    assert!(on(&v, &coin, None).is_empty());
}
