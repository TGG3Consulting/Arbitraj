//! Файл: tests/bsc_dex_connection_inherit.rs
//! Что делает: аудит settle-node п. 8 — «Проверить подключение» площадки DEX показывает, какие значения действуют из
//! общей области (connection_inherit.rs): у base_dex своего bsc.blocks_poll_ms нет — в списке со значением всей
//! системы; своё bsc.node_stall_alert_s — не в списке; адрес ленты квитанций (bsc.receipts_node_urls, local_only) у
//! площадки с профилем сети общим значением не читается (Store::resolve) — не в списке. Значения — условные числа теста.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{connection_inherit, ctx}, tests/native_common.

mod native_common;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::connection_inherit;
use arb::venues::bsc_dex::ctx::Place;
use serde_json::json;

#[tokio::test]
async fn inherited_values_are_listed() {
    let mut ctx = native_common::ctx("conn-inherit").await;
    ctx.place = Place {
        id: "base_dex",
        all: &["bsc_dex", "base_dex"],
    };
    let v = Scope::Venue("base_dex".into());
    for (k, scope, val) in [
        ("bsc.blocks_poll_ms", Scope::Global, json!(500)),
        ("bsc.node_stall_alert_s", Scope::Global, json!(30)),
        ("bsc.node_stall_alert_s", v, json!(10)),
        (
            "bsc.receipts_node_urls",
            Scope::Global,
            json!(["https://node.example"]),
        ),
    ] {
        ctx.settings.set(k, scope, Some(val), "тест").await.unwrap();
    }
    let t = connection_inherit::check(&ctx).unwrap();
    assert!(t.contains("bsc.blocks_poll_ms = 500"), "{t}");
    assert!(!t.contains("bsc.node_stall_alert_s"), "{t}");
    assert!(!t.contains("bsc.receipts_node_urls"), "{t}");
}
