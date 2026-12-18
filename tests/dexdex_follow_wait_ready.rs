//! Файл: tests/dexdex_follow_wait_ready.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд С-2б-5) — без dex_dex.follow_wait_max_ms служба вселенной пулов не
//! стартует (pools/universe.rs ready — как без dex_dex.universe_batch: причина NotConfigured с ключом настройки, её
//! пишет в журнал Warn settings_wait::until_ok); со сроком — годна. Срока «по умолчанию» (ждать без срока) нет.
//! Остальные настройки службы заданы, адрес Multicall3 — из записи вызовов узла BSC (tests/data/node_calls_2026-10-24.json,
//! цель aggregate3).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (окружение Parts), arb::venues::bsc_dex::pools::universe (ready).

mod route_common;

use serde_json::{Value, json};

use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe;

/// Адрес Multicall3 из записи: цель вызова aggregate3. Ошибок нет (паника теста — записи нет).
fn recorded_multicall() -> String {
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string("tests/data/node_calls_2026-10-24.json").unwrap()).unwrap();
    let call = v["calls"].as_array().unwrap().iter().find(|c| c["name"].as_str().unwrap().contains("aggregate3")).unwrap();
    call["params"][0]["to"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn universe_does_not_start_without_follow_wait() {
    let p = Parts::new(route_common::ctx().await);
    let venue = Scope::Venue("bsc_dex".into());
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.universe_rps", json!(100)),
        ("dex_dex.universe_batch", json!(50)),
        ("dex.multicall3", json!(recorded_multicall())),
    ] {
        p.ctx.settings.set(n, venue.clone(), Some(v), "тест").await.unwrap();
    }
    p.ctx.settings.set("cpu.threads_max", Scope::Global, Some(json!(2)), "тест").await.unwrap();
    let ctx = p.service_ctx();
    let e = universe::ready(&ctx).err().expect("без dex_dex.follow_wait_max_ms служба вселенной стартовала");
    assert_eq!(e.code, ErrorCode::NotConfigured);
    let text = format!("{} {:?}", e.message, e.setting);
    assert!(text.contains("dex_dex.follow_wait_max_ms"), "причина не называет настройку: {text}");
    p.ctx.settings.set("dex_dex.follow_wait_max_ms", venue, Some(json!(1500)), "тест").await.unwrap();
    assert!(universe::ready(&ctx).is_ok(), "со сроком ожидания служба вселенной не годна: {:?}", universe::ready(&ctx).err());
}
