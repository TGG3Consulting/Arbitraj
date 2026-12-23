//! Файл: tests/nocex_579_p_path.rs
//! Что делает: решение 579, этап 2, Т4 (проект рев.6, заметки судьи — nocex/design.md §0 Р3, §9) — путь циклов в
//! режиме Площадки на настоящем Parts / адаптере (SQLite настроек и журнала — route_common::ctx), без узла:
//! - вне П (НЕТ / ЖДЁТ / Р) — прежний путь: cycle_q = Ok (universe_link.rs cycle_quoting), путь заёмщика и исполнителя —
//!   прежние quoting / env, сверка исхода — Parts как есть (голова Parts.heads);
//! - в П — вселенной нет или она не готова: NotConfigured с причиной (why_not), а не прежний путь по рынку; заёмщик и
//!   исполнитель — та же причина; сверка исхода — голова окружения цикла (cycle_env: своя голова вселенной при own);
//! - передача П → Р — StaleData;
//! - адаптер: attach без бирж → П, dex_cycles при dex_dex.enabled = да — NotConfigured «Площадка (рынка нет)», а не
//!   пустой список прежнего пути.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{parts, cycle_parts, resubscribe::place, BscDex}.

mod route_common;

use std::sync::atomic::Ordering;

use serde_json::json;
use tokio::sync::mpsc;

use arb::gateway::contract::Venue;
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::resubscribe::place::Mode;

/// Настройка площадки bsc_dex. Паника — запись не прошла (это тест).
async fn set(c: &arb::venues::bsc_dex::ctx::Ctx, name: &str, v: serde_json::Value) {
    let s = Scope::Venue("bsc_dex".into());
    c.settings.set(name, s, Some(v), "тест").await.unwrap();
}

#[tokio::test]
async fn t4_outside_p_old_path_inside_p_reason() {
    let p = Parts::new(route_common::ctx().await);
    for m in [Mode::No, Mode::Wait, Mode::R] {
        p.place.set(m);
        assert!(p.cycle_q().is_ok(), "{m:?}: прежний путь");
        assert!(
            p.cycle_way().is_ok(),
            "{m:?}: заёмщик и исполнитель — прежние"
        );
        p.heads.observe(10);
        assert_eq!(p.resolve_parts().heads.latest().map(|h| h.number), Some(10));
    }
    p.place.set(Mode::P);
    let e = p.cycle_q().err().expect("ожидалась ошибка");
    assert_eq!(e.code, ErrorCode::NotConfigured);
    assert!(
        e.message.contains("служба вселенной не запускалась"),
        "{}",
        e.message
    );
    assert_eq!(
        p.cycle_way().err().expect("ожидалась ошибка").code,
        ErrorCode::NotConfigured
    );
    let u = p.universe();
    let e = p.cycle_q().err().expect("ожидалась ошибка");
    assert!(
        e.message.contains("служба вселенной не работает"),
        "{}",
        e.message
    );
    // Сверка исхода в П — голова окружения цикла: своя голова вселенной (own).
    u.own.store(true, Ordering::Release);
    u.heads.observe(20);
    assert_eq!(p.resolve_parts().heads.latest().map(|h| h.number), Some(20));
    p.place.hand();
    assert_eq!(
        p.cycle_q().err().expect("ожидалась ошибка").code,
        ErrorCode::StaleData
    );
    assert_eq!(
        p.cycle_way().err().expect("ожидалась ошибка").code,
        ErrorCode::StaleData
    );
}

#[tokio::test]
async fn t4_adapter_dex_cycles_in_p_is_reason() {
    let c = route_common::ctx().await;
    set(&c, "venue.enabled", json!(true)).await;
    set(&c, "dex_dex.enabled", json!(true)).await;
    let v = BscDex::new(c);
    let (tx, _rx) = mpsc::channel::<MarketEvent>(4096);
    v.attach_place(tx, true).await.unwrap();
    let e = v.dex_cycles().await.expect_err("ожидалась ошибка");
    assert_eq!(e.code, ErrorCode::NotConfigured);
    assert!(e.message.contains("Площадка (рынка нет)"), "{}", e.message);
}
