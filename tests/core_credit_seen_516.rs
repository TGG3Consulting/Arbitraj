//! Файл: tests/core_credit_seen_516.rs
//! Что делает: решение 516, факт 6 (тест 10 проекта) — «площадка присылает поступления» (credit_watch venue_seen, от
//! него зависит тревога credit_mismatch «депозит зачислен, а поступления нет») ставит только своё событие Deposit.
//! Записанные кадры ACCOUNT_UPDATE BingX 11.12.2026 14:52–14:54 (SHOPINX: m = ASSET_TRANSFER ×2, ORDER ×2, DEPOSIT нет),
//! разобранные адаптером (venues/bingx/account_update.rs), → venue_seen(bingx) = нет: ложной тревоги нет. Пара:
//! поступление из записанной квитанции BSC QNTB‑1 на bsc_dex (Deposit) → venue_seen(bsc_dex) = да: тревога возможна.
//! Кто вызывает: cargo test. От чего зависит: tests/credit_race_common, arb::venues::bingx::account_update, arb::core.

mod credit_race_common;

use chrono::Utc;

use arb::core::credit_event;
use arb::venues::bingx::account_update::{Frame, parse};
use credit_race_common::*;

#[tokio::test]
async fn bingx_without_deposit_frames_is_not_seen() {
    let core = start("seen").await;
    let (hash, asset, amount) = receipt("0x0696");
    let t = ticket(&core, "d0", &asset, amount, Utc::now());
    let mut reasons = Vec::new();
    for row in lines("bingx_account.jsonl") {
        let Frame::Update {
            reason, changes, ..
        } = parse(row["m"].as_str().unwrap(), &venue("bingx"))
        else {
            panic!("кадр ACCOUNT_UPDATE не разобран");
        };
        reasons.push(reason);
        for b in changes {
            credit_event::on_change(&core, b).await;
        }
    }
    assert!(
        !reasons.iter().any(|r| r == "DEPOSIT"),
        "в записи DEPOSIT нет"
    );
    assert_eq!(reasons.len(), 4);
    assert!(
        !t.venue_seen(&venue("bingx")),
        "ORDER/ASSET_TRANSFER — не поступление"
    );
    credit_event::on_change(&core, deposit(&hash, &asset, amount)).await;
    assert!(t.venue_seen(&venue("bsc_dex")), "своё поступление Deposit");
}
