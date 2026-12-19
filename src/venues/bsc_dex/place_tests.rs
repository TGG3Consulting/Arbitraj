//! Файл: venues/bsc_dex/place_tests.rs (модуль resubscribe::place::place_tests, только тесты)
//! Что делает: решение 579, этап 1 — ветка «после остановки подписки» (Р —список=∅→ П / НЕТ) на настоящем Parts
//! (SQLite настроек и журнала, без узла): прежний `stop` и вход в П — настоящий код. Режим Р ставится прямо в состояние
//! автомата: удачная рыночная подписка требует узла (pools/market.rs:66 eth_blockNumber), записи п. 5б ещё нет.
//! - Г3: у сети есть биржи (ЖДЁТ), подписка шла (Р), биржи выключили — пустой список → stop (Parts.tokens очищены) → П,
//!   задачи П идут, одна запись «запущена (после остановки подписки)»;
//! - Т1б / Г4: экземпляр с биржами, DEX выключили (venue.enabled = нет) — detach и пустой список в любом порядке →
//!   НЕТ, ни задач, ни записи «запущена».
//!
//! Кто вызывает: cargo test --lib.
//! От чего зависит: place.rs, place_tasks.rs, resubscribe.rs (Subs), settings_epoch.rs (tests::ctx).
//! Настройки: venue.enabled [bsc_dex] — пишет тест.

use serde_json::json;
use tokio::sync::mpsc;

use crate::core::types::Asset;
use crate::gateway::events::MarketEvent;
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::parts::Parts;
use crate::venues::bsc_dex::resubscribe::Subs;
use crate::venues::bsc_dex::settings_epoch::tests::ctx;

use super::{Mode, Note, text};

/// Площадка bsc_dex: venue.enabled. Паника — запись не прошла (это тест).
async fn enabled(p: &Parts, on: bool) {
    let v = Scope::Venue("bsc_dex".into());
    p.ctx
        .settings
        .set("venue.enabled", v, Some(json!(on)), "тест")
        .await
        .unwrap();
}

/// Сколько записей venue.heads с текстом записи `n` (повторы решения 155 — тоже). Ошибок нет.
async fn notes(p: &Parts, n: Note) -> usize {
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    all.iter()
        .filter(|e| e.kind == "venue.heads" && e.message == text(n))
        .map(|e| e.repeats.unwrap_or(1) as usize)
        .sum()
}

/// ЖДЁТ (у сети есть биржи), затем режим Р (см. шапку) и рыночный список в Parts.tokens. Ошибок нет.
async fn r_with_cex(p: &Parts, subs: &Subs, tx: &mpsc::Sender<MarketEvent>) {
    subs.attach_place(p, tx.clone(), false).await.unwrap();
    assert_eq!(subs.place().mode(), Mode::Wait);
    subs.place.run.lock().unwrap().state.mode = Mode::R;
    let coin = Asset {
        chain: None,
        ticker: "CAKE".into(),
        contract: Some(alloy_primitives::Address::repeat_byte(0x0e)),
    };
    p.tokens.set(&[coin]);
}

#[tokio::test]
async fn g3_after_stop_starts_place() {
    let p = Parts::new(ctx("place-579-g3").await);
    enabled(&p, true).await;
    let subs = Subs::default();
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    r_with_cex(&p, &subs, &tx).await;
    subs.subscribe(&p, vec![], tx.clone()).await.unwrap();
    let (st, n) = subs.place().snapshot();
    assert_eq!(st.mode, Mode::P);
    assert!(n > 0, "задачи Площадки идут");
    assert!(
        p.tokens.all().is_empty(),
        "прежний stop очистил список рынка"
    );
    assert_eq!(notes(&p, Note::StartedAfterStop).await, 1);
    assert_eq!(notes(&p, Note::NotStarted).await, 1);
}

#[tokio::test]
async fn t1b_dex_off_stop_then_detach() {
    let p = Parts::new(ctx("place-579-t1b-a").await);
    enabled(&p, true).await;
    let subs = Subs::default();
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    r_with_cex(&p, &subs, &tx).await;
    enabled(&p, false).await;
    subs.subscribe(&p, vec![], tx.clone()).await.unwrap();
    subs.detach_place(&p).await.unwrap();
    assert_eq!(subs.place().snapshot().1, 0);
    assert_eq!(subs.place().mode(), Mode::No);
    let started = notes(&p, Note::StartedAfterStop).await + notes(&p, Note::StartedNoCex).await;
    assert_eq!(started, 0);
}

#[tokio::test]
async fn t1b_dex_off_detach_then_stop() {
    let p = Parts::new(ctx("place-579-t1b-b").await);
    enabled(&p, true).await;
    let subs = Subs::default();
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    r_with_cex(&p, &subs, &tx).await;
    enabled(&p, false).await;
    subs.detach_place(&p).await.unwrap();
    assert_eq!(
        subs.place().mode(),
        Mode::R,
        "detach в Р рыночные задачи не трогает"
    );
    subs.subscribe(&p, vec![], tx.clone()).await.unwrap();
    assert_eq!(subs.place().snapshot().1, 0);
    assert_eq!(subs.place().mode(), Mode::No);
    let started = notes(&p, Note::StartedAfterStop).await + notes(&p, Note::StartedNoCex).await;
    assert_eq!(started, 0);
}
