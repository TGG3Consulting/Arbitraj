//! Файл: core/day_pair_cycle_tests.rs
//! Что проверяет: сеть в id пары (аудит Base/Ethereum 28.11.2026, day_pair_cycle.rs). Две площадки DEX (bsc — сеть по
//! умолчанию, base): циклы и направления биржа ↔ DEX BSC — прежние пары («dex_dex», «mexc:dex_cex»), Base — свои
//! («dex_dex@base», «mexc:dex_cex@base»); площадка второго шага лимита и площадка покупки просадки — DEX этой сети;
//! значение лимита — общая область без сети; сделка Base не попадает в пару BSC (слепок просадки BSC её не видит).
//! Кто вызывает: cargo test.
//! От чего зависит: day_pair.rs, day_pair_cycle.rs, drawdown_fact.rs, test_core.rs.

use serde_json::json;

use super::{chain_of, split, with_chain};
use crate::core::day_pair;
use crate::core::engine::wr;
use crate::core::types::{Asset, ChainId, Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::value::Scope;
use crate::settings::venue_dir::DirKind;

#[test]
fn chain_suffix_is_parsed_and_default_chain_keeps_legacy_id() {
    assert_eq!(split("dex_dex"), ("dex_dex", None));
    assert_eq!(split("dex_dex@base"), ("dex_dex", Some("base")));
    assert_eq!(chain_of("mexc:dex_cex@base"), Some("base"));
    assert_eq!(chain_of("mexc:dex_cex"), None);
    let base = ChainId("base".into());
    assert_eq!(
        with_chain("dex_dex".into(), DirKind::DexDex, None),
        "dex_dex"
    );
    assert_eq!(
        with_chain("dex_dex".into(), DirKind::DexDex, Some(&base)),
        "dex_dex@base"
    );
    assert_eq!(
        with_chain("mexc:cex_cex".into(), DirKind::CexCex, Some(&base)),
        "mexc:cex_cex"
    );
    assert_eq!(day_pair::label("dex_dex@base"), "DEX ↔ DEX (base)");
    assert_eq!(day_pair::label("dex_dex"), "DEX ↔ DEX");
    // Решение 534: «биржа → биржа» с сетью — пара новой базы (в старой такой id не создаётся).
    assert!(day_pair::is_pair("mexc:cex_cex@base"));
    assert_eq!(
        day_pair::kind_of("mexc:cex_cex@base"),
        Some(DirKind::CexCex)
    );
}

#[tokio::test]
async fn pairs_of_each_chain_are_separate() {
    let path = std::env::temp_dir().join(format!(
        "arb-day-pair-chain-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let s = core.inner.deps.settings.clone();
    for (name, scope, value) in [
        ("dex.chain", Scope::Venue("bsc_dex".into()), json!("bsc")),
        ("dex.chain", Scope::Venue("base_dex".into()), json!("base")),
        ("dex.default_chain", Scope::Global, json!("bsc")),
    ] {
        s.set(name, scope, Some(value), "тест").await.unwrap();
    }
    *wr(&core.inner.kinds) = vec![
        (VenueId("mexc".into()), VenueKind::Cex),
        (VenueId("bsc_dex".into()), VenueKind::Dex),
        (VenueId("base_dex".into()), VenueKind::Dex),
    ];
    let dir = |buy: &str, sell: &str| Direction {
        asset: Asset {
            chain: None,
            ticker: "X".into(),
            contract: None,
        },
        buy_on: VenueId(buy.into()),
        sell_on: VenueId(sell.into()),
        buy_cash: crate::core::types::Cash::Base,
        sell_cash: crate::core::types::Cash::Base,
    };
    let bsc_cycle = day_pair::of_direction(&core, &dir("bsc_dex", "bsc_dex"));
    let base_cycle = day_pair::of_direction(&core, &dir("base_dex", "base_dex"));
    assert_eq!(bsc_cycle, "dex_dex");
    assert_eq!(base_cycle, "dex_dex@base");
    let bsc_out = day_pair::of_direction(&core, &dir("bsc_dex", "mexc"));
    let base_out = day_pair::of_direction(&core, &dir("base_dex", "mexc"));
    assert_eq!(bsc_out, "mexc:dex_cex");
    assert_eq!(base_out, "mexc:dex_cex@base");
    assert_eq!(
        day_pair::of_direction(&core, &dir("mexc", "base_dex")),
        "mexc:cex_dex@base"
    );
    assert_eq!(
        day_pair::venue_or_dex(&core, &bsc_cycle).as_deref(),
        Some("bsc_dex")
    );
    assert_eq!(
        day_pair::venue_or_dex(&core, &base_cycle).as_deref(),
        Some("base_dex")
    );
    assert_eq!(
        day_pair::venue_or_dex(&core, &base_out).as_deref(),
        Some("mexc")
    );
    assert_eq!(day_pair::kind_of(&base_out), Some(DirKind::DexToCex));
    assert_eq!(
        day_pair::venue_dir(&base_cycle).map(|vd| vd.scope()),
        day_pair::venue_dir("dex_dex").map(|vd| vd.scope())
    );
    let all = day_pair::all(&core);
    for p in [&bsc_cycle, &base_cycle, &bsc_out, &base_out] {
        assert!(all.contains(p), "{p}: {all:?}");
    }
    // Площадка покупки просадки «DEX → MEXC» — кошелёк строки mexc на DEX своей сети.
    let a = s.accounts();
    a.add("w1", "Основной", "wallet.w1.key", "wallet:w1", "тест")
        .await
        .unwrap();
    a.map_set("mexc", Some("w1"), "тест").await.unwrap();
    let pl_bsc = crate::core::drawdown_fact::place(&core, &bsc_out).unwrap();
    let pl_base = crate::core::drawdown_fact::place(&core, &base_out).unwrap();
    assert_eq!(pl_bsc.venue.0, "bsc_dex");
    assert_eq!(pl_base.venue.0, "base_dex");
    // Лимит задан только у площадки base_dex — у пары циклов Base он есть, у пары BSC — нет.
    s.set(
        day_pair::SETTING,
        Scope::Venue("base_dex".into()),
        Some(json!("10")),
        "тест",
    )
    .await
    .unwrap();
    assert!(day_pair::is_set(&core, &base_cycle));
    assert!(!day_pair::is_set(&core, &bsc_cycle));
}
