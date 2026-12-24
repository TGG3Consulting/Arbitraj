//! Файл: venues/bsc_dex/rfq_active_tests.rs (модуль rfq_active::tests, только тесты)
//! Что делает: решение 642 — «активен источник» по монете: включённый PancakeSwap X с записанным профилем Ethereum
//! (tests/data/first_run_dex_2026-11-26/pancakex_profiles.json) активен у WETH (она в списке токенов) и не активен у UNI;
//! прежнее правило (active) считает его активным у обеих при любом режиме; отсев и эпоха (by_mode) при on — по монете.
//! Кто вызывает: cargo test --lib.
//! От чего зависит: rfq_active.rs, pancakex/{mod, book}.rs, hashflow/recovery_tests.rs (окружение без узла).
//! Настройки: pancakex.*, dex.size_quote_memory [eth_dex] — пишет тест.

use alloy_primitives::{Address, address};
use serde_json::{Value, json};

use super::{active, by_mode, of_coin};
use crate::core::types::{Asset, Side};
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::hashflow::recovery_tests;
use crate::venues::bsc_dex::parts::Parts;
use crate::venues::bsc_dex::quote::size_memory::SETTING;

const USDT: Address = address!("0xdac17f958d2ee523a2206206994597c13d831ec7");
const WETH: Address = address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");
const UNI: Address = address!("0x1f9840a85d5af5bf1d1762f925bdaddc4201f984");

fn coin(ticker: &str, a: Address) -> Asset {
    Asset {
        chain: None,
        ticker: ticker.into(),
        contract: Some(a),
    }
}

async fn set(p: &Parts, name: &str, v: Value) {
    let scope = Scope::Venue(p.ctx.place.id.into());
    let done = p.ctx.settings.set(name, scope, Some(v), "тест").await;
    assert!(done.is_ok(), "{name}: настройка не принята");
}

#[tokio::test]
async fn pancakex_is_active_only_for_its_own_tokens() {
    let dir = recovery_tests::directory("rfq-coin-642", 1);
    let p = recovery_tests::parts(&dir, 1, Address::repeat_byte(0x42)).await;
    let data: Value = serde_json::from_str(include_str!(
        "../../../tests/data/first_run_dex_2026-11-26/pancakex_profiles.json"
    ))
    .unwrap();
    for (name, v) in [
        ("dex.evm_chain_id", json!(1)),
        ("venue.quote_asset", json!("USDT")),
        ("pancakex.contracts", data["ethereum"]["contracts"].clone()),
        ("pancakex.tokens", data["ethereum"]["tokens"].clone()),
        ("pancakex.base_url", json!("https://x.pancakeswap.com")),
        ("pancakex.slippage_bps", json!(10)),
        ("pancakex.max_lifetime_sec", json!(196)),
        ("pancakex.trading", json!(true)),
    ] {
        set(&p, name, v).await;
    }
    let (weth, uni) = (coin("WETH", WETH), coin("UNI", UNI));
    p.tokens
        .set(&[coin("USDT", USDT), weth.clone(), uni.clone()]);
    for side in [None, Some(Side::Buy), Some(Side::Sell)] {
        assert!(of_coin(&p, &weth, side), "{side:?}: WETH в списке");
        assert!(!of_coin(&p, &uni, side), "{side:?}: UNI в списке нет");
        assert!(active(&p, &uni, side), "не задана — прежнее правило");
    }
    for (mode, uni_active) in [("off", true), ("check", true), ("on", false)] {
        set(&p, SETTING, json!(mode)).await;
        assert_eq!(by_mode(&p, &uni, None), uni_active, "{mode}");
        assert!(by_mode(&p, &weth, None), "{mode}");
        assert!(
            active(&p, &uni, None),
            "{mode}: quote_fills и продажа — прежнее правило"
        );
    }
}
