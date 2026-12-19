//! Файл: tests/nocex_579_universe_wait.rs
//! Что делает: решение 579, этап 2, Т12 и Р4 (проект рев.6, заметки судьи — nocex/design.md §6; таблица cc 13, Б2в) —
//! сеанс вселенной (pools/universe_live.rs run) на настоящем Parts без узла:
//! - BSC с биржами (биржа bingx включена, строка маппинга на bsc_dex — cex_configured = Some(true)), связи с рынком нет,
//!   режим ЖДЁТ — сеанс ждёт подписку (причина WAIT_MARKET в состоянии вселенной), как до 579;
//! - режим стал П (зеркало Parts.place) — ожидание снято без новой связи и без смены настроек: причина ожидания сброшена
//!   (Р4: в П вселенная рынок не ждёт).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{parts, pools::universe_live, resubscribe::place},
//! settings (venue_kinds, accounts).

mod route_common;

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::{Mutex, Notify, mpsc};

use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_live;
use arb::venues::bsc_dex::resubscribe::place::Mode;
use arb::venues::bsc_dex::universe_link::cex_configured;

/// Ждёт, пока причина ожидания вселенной не станет `want(reason)` (до 5 с). Возвращает: дождался ли. Ошибок нет.
async fn until(
    u: &arb::venues::bsc_dex::parts_universe::Universe,
    want: impl Fn(Option<&str>) -> bool,
) -> bool {
    for _ in 0..100 {
        if want(u.status().reason.as_deref()) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test]
async fn t12_wait_market_then_p_stops_waiting() {
    let p = Parts::new(route_common::ctx().await);
    let s = &p.ctx.settings;
    s.venue_kinds().set([
        ("bingx".to_string(), VenueKind::Cex),
        ("bsc_dex".to_string(), VenueKind::Dex),
    ]);
    s.set(
        "venue.enabled",
        Scope::Venue("bingx".into()),
        Some(json!(true)),
        "тест",
    )
    .await
    .unwrap();
    let a = s.accounts();
    a.add("w1", "Основной", "wallet.w1.key", "wallet:w1", "тест")
        .await
        .unwrap();
    a.map_set("bingx", Some("w1"), "тест").await.unwrap();
    assert_eq!(cex_configured(&p.ctx), Some(true));
    p.place.set(Mode::Wait);
    let u = p.universe();
    let (tx, rx) = mpsc::channel(8);
    let found = Arc::new(Mutex::new(rx));
    let run = universe_live::run(
        p.clone(),
        u.clone(),
        Arc::new(Notify::new()),
        (found, tx),
        Default::default(),
        1,
    );
    let task = tokio::spawn(run);
    let waits = |r: Option<&str>| r.is_some_and(|r| r.contains("ждём подписку на рынок"));
    assert!(until(&u, waits).await, "ЖДЁТ, связи нет — WAIT_MARKET");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        waits(u.status().reason.as_deref()),
        "без смены режима ожидание держится"
    );
    p.place.set(Mode::P);
    assert!(
        until(&u, |r| !waits(r)).await,
        "П — вселенная рынок не ждёт"
    );
    task.abort();
}
