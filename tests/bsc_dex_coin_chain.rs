//! Файл: tests/bsc_dex_coin_chain.rs
//! Что делает: аудит settle-node п. 4 — справочник монет площадки DEX (coins.rs networks, контракт coin_networks): сеть
//! монеты Asset.chain. Площадка одна (bsc_dex) или в сети по умолчанию — None, как раньше (справочник BSC прежний);
//! площадка другой сети (base_dex при dex.default_chain = bsc) — Some(dex.chain), тот же вид, что у ядра
//! (core/chain.rs chain_at/tag): ядро сверяет запись DEX по сети и адресу (core/precheck.rs). Запись реестра — пул
//! USDT/WBNB из tests/native_common (вид записи), сеть не нужна.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{coins, pools::registry, ctx}, tests/native_common.

mod native_common;

use arb::core::types::ChainId;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::coins;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::pools::registry::Registry;
use serde_json::json;

#[tokio::test]
async fn coin_chain_follows_dex_network() {
    let mut ctx = native_common::ctx("coin-chain").await;
    let reg = Registry::default();
    reg.put(native_common::entry("pancakeswap_v2", None));
    for v in ["bsc_dex", "base_dex"] {
        ctx.settings
            .set(
                "venue.bsc_network",
                Scope::Venue(v.into()),
                Some(json!("BEP20")),
                "тест",
            )
            .await
            .unwrap();
    }
    // Одна площадка — сеть по умолчанию, без чтения настроек: как до аудита.
    let one = coins::networks(&ctx, &reg).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].asset.chain, None);
    // Две площадки: bsc_dex в сети по умолчанию — None; base_dex — Some("base").
    let all: &'static [&'static str] = &["bsc_dex", "base_dex"];
    for (k, scope, val) in [
        ("dex.default_chain", Scope::Global, json!("bsc")),
        ("dex.chain", Scope::Venue("bsc_dex".into()), json!("bsc")),
        ("dex.chain", Scope::Venue("base_dex".into()), json!("base")),
    ] {
        ctx.settings.set(k, scope, Some(val), "тест").await.unwrap();
    }
    ctx.place = Place { id: "bsc_dex", all };
    assert_eq!(coins::networks(&ctx, &reg).unwrap()[0].asset.chain, None);
    ctx.place = Place {
        id: "base_dex",
        all,
    };
    assert_eq!(
        coins::networks(&ctx, &reg).unwrap()[0].asset.chain,
        Some(ChainId("base".into()))
    );
}

/// Аудит settle-node п. 10: у площадки с профилем сети (base_dex) без своего venue.bsc_network справочник DEX —
/// понятная причина NotConfigured (venue.bsc_network — evm_profiles::local_only: значение другой площадки не действует).
#[tokio::test]
async fn profile_venue_needs_own_network_name() {
    let mut ctx = native_common::ctx("coin-chain-net").await;
    ctx.place = Place {
        id: "base_dex",
        all: &["bsc_dex", "base_dex"],
    };
    let reg = Registry::default();
    reg.put(native_common::entry("pancakeswap_v2", None));
    assert!(arb::settings::evm_profiles::local_only("venue.bsc_network"));
    let e = coins::networks(&ctx, &reg).unwrap_err();
    assert_eq!(e.code, arb::gateway::errors::ErrorCode::NotConfigured);
    assert!(
        e.message.contains("base_dex") && e.message.contains("venue.bsc_network"),
        "{}",
        e.message
    );
}
