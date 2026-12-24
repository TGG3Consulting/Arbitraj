//! Файл: tests/universe_620_restart.rs
//! Что делает: решение 620 (К6, С4-2) — упавший сеанс слушателей вселенной служба (pools/universe.rs run) поднимает сама.
//! Рыночный реестр — запись routes_2026-10-29 (tests/route_common), адрес Multicall3 — из записи вызовов узла BSC.
//! Падение настоящее: при dex_dex.universe_batch больше предела канала tokio сеанс (universe_live.rs — канал
//! пробуждённых на размер пачки) паникует. Проверка:
//! 1. паника — в журнале и состоянии службы с текстом, «служба работает» нет;
//! 2. сеанс поднимается снова через dex.verify_retry_s БЕЗ изменения настроек — вторая запись о падении;
//! 3. размер пачки исправили — сеанс работает.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::pools::universe (run).

mod route_common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe;

/// Адрес Multicall3 из записи: цель вызова aggregate3. Ошибок нет (паника теста — записи нет).
fn recorded_multicall() -> String {
    let text = std::fs::read_to_string("tests/data/node_calls_2026-10-24.json").unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let calls = v["calls"].as_array().unwrap();
    let call = calls
        .iter()
        .find(|c| c["name"].as_str().unwrap().contains("aggregate3"))
        .unwrap();
    call["params"][0]["to"].as_str().unwrap().to_string()
}

/// Сколько раз в журнале падение сеанса (повторы одной причины — счётчиком записи). Ошибок нет.
async fn falls(p: &Parts) -> i64 {
    p.ctx.journal.flushed().await;
    let list = p.ctx.journal.list(500, None).await.unwrap();
    let mine = list.iter().filter(|e| {
        e.kind == universe::KIND && e.message.contains("сеанс слушателей кончился сам (паника:")
    });
    mine.map(|e| e.repeats.unwrap_or(1).max(1)).sum()
}

#[tokio::test]
async fn crashed_session_is_restarted_without_settings_change() {
    let p = route_common::parts().await;
    let venue = Scope::Venue("bsc_dex".into());
    // 4·10^18 > tokio Semaphore::MAX_PERMITS (usize::MAX >> 3 ≈ 2,3·10^18) — канал сеанса не создаётся.
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.universe_rps", json!(100)),
        (
            "dex_dex.universe_batch",
            json!(4_000_000_000_000_000_000_i64),
        ),
        ("dex_dex.follow_wait_max_ms", json!(1500)),
        ("dex.verify_retry_s", json!(1)),
        ("dex.multicall3", json!(recorded_multicall())),
    ] {
        p.ctx
            .settings
            .set(n, venue.clone(), Some(v), "тест")
            .await
            .unwrap();
    }
    p.ctx
        .settings
        .set("cpu.threads_max", Scope::Global, Some(json!(2)), "тест")
        .await
        .unwrap();
    let (tx, _rx) = mpsc::channel(64);
    let market = p.pools(tx);
    p.market_link.publish(&market);
    let u = p.universe();
    let service = tokio::spawn(universe::run(p.clone(), Arc::new(Notify::new())));
    let mut seen = 0;
    for _ in 0..200 {
        seen = falls(&p).await;
        if seen >= 2 {
            break;
        }
        assert!(
            !u.running.load(Ordering::Acquire),
            "упавший сеанс числится работающим"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        seen >= 2,
        "сеанс не поднят без изменения настроек: падений {seen}"
    );
    assert!(!service.is_finished(), "служба завершилась");
    p.ctx
        .settings
        .set("dex_dex.universe_batch", venue, Some(json!(50)), "тест")
        .await
        .unwrap();
    for _ in 0..200 {
        if u.running.load(Ordering::Acquire) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        u.running.load(Ordering::Acquire),
        "после исправления сеанс не работает: {:?}",
        u.status().reason
    );
    service.abort();
}
