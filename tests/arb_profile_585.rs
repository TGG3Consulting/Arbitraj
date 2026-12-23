//! Файл: tests/arb_profile_585.rs
//! Что проверяет: решение 585 — профиль сети Arbitrum One у площадки arb_dex (settings/evm_profiles.rs): адреса узла и
//! имя сети монет только свои (store.rs resolve, local_only), каналы — только секвенсор (send/channels.rs), модель газа
//! и chainId сверяются с профилем. BSC (bsc_dex) — без изменений: узел из общей области, свои каналы, модель legacy.
//! Записи: tests/data/first_run_dex_2026-11-26/first_run_operating_evidence.json (снимок настроек живого бота
//! 25.11.2026, network_comparisons bsc_dex и arb_dex), tests/data/arbitrum_node_2026-11-19/01_eth_chainId.json
//! (eth_chainId своего узла Arbitrum). Моков нет: настоящая SQLite настроек.

mod native_common;

use arb::settings::{evm_profiles, scope::Scope};
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::send::{
    channels,
    gas_mode::{self, GasMode},
};
use serde_json::{Value, json};

const EVIDENCE: &str =
    include_str!("data/first_run_dex_2026-11-26/first_run_operating_evidence.json");

/// chainId своего узла Arbitrum из записи. Паника — запись повреждена.
fn node_chain_id() -> u64 {
    let v: Value = serde_json::from_str(include_str!(
        "data/arbitrum_node_2026-11-19/01_eth_chainId.json"
    ))
    .unwrap();
    u64::from_str_radix(v["result"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

/// Каналы, которые у площадки сети профиля не BSC: открытые каналы профилей Base, Ethereum и секвенсор Arbitrum.
const NOT_BSC: [&str; 3] = ["base_public", "ethereum_public", "sequencer"];

#[test]
fn arbitrum_profile_matches_recorded_node() {
    let p = evm_profiles::profile("arb_dex").expect("профиль arb_dex");
    assert_eq!(p.evm_chain_id, node_chain_id());
    assert_eq!(
        (p.chain, p.gas_mode, p.public_channel),
        ("arbitrum", "eip1559_l1", "sequencer")
    );
    assert!(p.op_gas_price_oracle.is_none());
    assert_eq!(
        evm_profiles::by_chain_id(42161).map(|p| p.venue),
        Some("arb_dex")
    );
    assert_eq!(evm_profiles::legacy_network_mode(42161), Some(p.gas_mode));
    assert_eq!(evm_profiles::legacy_network_mode(56), Some("legacy"));
    assert!(evm_profiles::profile("bsc_dex").is_none());
    assert!(evm_profiles::by_chain_id(56).is_none());
}

/// Значения записанного снимка (bsc_dex и arb_dex своими областями, общие — общей) — в хранилище теста.
async fn load_snapshot(s: &arb::settings::store::Store) {
    let ev: Value = serde_json::from_str(EVIDENCE).unwrap();
    for row in ev["network_comparisons"].as_array().unwrap() {
        let scope = match row["scope"]["kind"].as_str().unwrap() {
            "Global" => Scope::Global,
            _ => Scope::Venue(row["scope"]["id"].as_str().unwrap().into()),
        };
        let name = row["name"].as_str().unwrap();
        s.set(name, scope, Some(row["value"].clone()), "тест")
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn bsc_unchanged_arbitrum_isolated_on_recorded_settings() {
    let mut c = native_common::ctx("arb-profile-585").await;
    load_snapshot(&c.settings).await;
    let node = "https://bsc-rpc.publicnode.com";
    c.settings
        .set(
            "bsc.node_http_url",
            Scope::Global,
            Some(json!(node)),
            "тест",
        )
        .await
        .unwrap();
    for (venue, chain, id, mode) in [
        ("bsc_dex", "bsc", 56, "legacy"),
        ("arb_dex", "arbitrum", 42161, "eip1559_l1"),
    ] {
        let scope = Scope::Venue(venue.into());
        for (name, value) in [
            ("dex.chain", json!(chain)),
            ("dex.evm_chain_id", json!(id)),
            ("dex.gas_mode", json!(mode)),
        ] {
            c.settings
                .set(name, scope.clone(), Some(value), "тест")
                .await
                .unwrap();
        }
    }
    // BSC: узел — общая область, имя сети монет — своё из снимка, модель газа legacy, каналы — все, кроме чужих сетей.
    let s = &c.settings;
    assert!(!evm_profiles::isolated_transport(s, "bsc_dex"));
    assert_eq!(
        s.resolve("bsc.node_http_url", Some("bsc_dex"), None),
        Some(json!(node))
    );
    assert_eq!(
        s.resolve("venue.bsc_network", Some("bsc_dex"), None),
        Some(json!("BEP20"))
    );
    assert_eq!(gas_mode::read(&c).unwrap(), GasMode::Legacy);
    for ch in channels::ALL {
        assert_eq!(
            channels::compatible_ctx(&c, ch),
            !NOT_BSC.contains(&ch.id),
            "bsc_dex: {}",
            ch.id
        );
    }
    // Arbitrum: узел BSC общей области не наследуется, имя сети — своё из снимка, канал — только секвенсор.
    assert!(evm_profiles::isolated_transport(s, "arb_dex"));
    assert_eq!(s.resolve("bsc.node_http_url", Some("arb_dex"), None), None);
    assert_eq!(
        s.resolve("venue.bsc_network", Some("arb_dex"), None),
        Some(json!("arbitrum"))
    );
    c.place = Place {
        id: "arb_dex",
        all: &["bsc_dex", "arb_dex"],
    };
    assert_eq!(gas_mode::read(&c).unwrap(), GasMode::Eip1559L1);
    for ch in channels::ALL {
        assert_eq!(
            channels::compatible_ctx(&c, ch),
            ch.id == "sequencer",
            "arb_dex: {}",
            ch.id
        );
    }
    // Идентичность профиля: чужая сеть, модель газа или подпись агрегатором BSC не записываются.
    let arb = Scope::Venue("arb_dex".into());
    for (name, value) in [
        ("dex.evm_chain_id", json!(56)),
        ("dex.gas_mode", json!("legacy")),
        ("dex.chain", json!("bsc")),
        ("exec.via_kyber", json!(true)),
    ] {
        assert!(
            c.settings
                .set(name, arb.clone(), Some(value), "тест")
                .await
                .is_err(),
            "{name}"
        );
    }
    // Свой узел площадки Arbitrum читается своей областью.
    let own = "http://127.0.0.1:8547";
    c.settings
        .set("bsc.node_http_url", arb, Some(json!(own)), "тест")
        .await
        .unwrap();
    assert_eq!(
        c.settings
            .resolve("bsc.node_http_url", Some("arb_dex"), None),
        Some(json!(own))
    );
    assert_eq!(
        c.settings
            .resolve("bsc.node_http_url", Some("bsc_dex"), None),
        Some(json!(node))
    );
}
