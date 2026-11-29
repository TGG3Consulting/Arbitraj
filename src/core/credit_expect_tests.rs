//! Файл: core/credit_expect_tests.rs
//! Что проверяет: аудит rest_02, п. 0в — перевод расчётной монеты DEX денежного круга (USDC на Base,
//! dex.settlement_contract) — служебная денежная монета, единицы 1:1, как USDT (credit_expect::units), а не торгуемая
//! монета со сверкой единиц; чужой токен расчётной монетой не считается. Адреса: USDC Base — из записанного справочника
//! tests/data/bingx_2026-11-21; WETH — tests/data/base_ethereum_v2_probes.json.
//! Кто вызывает: cargo test.
//! От чего зависит: credit_expect.rs, settlement_market.rs (configured), chain.rs, test_core.rs.

use alloy_primitives::{Address, address};
use chrono::Utc;
use serde_json::json;

use super::{settlement_token, units};
use crate::core::engine::wr;
use crate::core::settlement_unit::UnitRatio;
use crate::core::types::{Asset, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::value::Scope;

const USDC_BASE: Address = address!("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913");
const WETH: Address = address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");

#[tokio::test]
async fn settlement_token_transfer_is_one_to_one() {
    let path = std::env::temp_dir().join(format!(
        "arb-credit-expect-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    *wr(&core.inner.kinds) = vec![(VenueId("base_dex".into()), VenueKind::Dex)];
    let s = core.inner.deps.settings.clone();
    let venue = |v: &str| Scope::Venue(v.into());
    for (name, scope, value) in [
        ("venue.quote_asset", venue("base_dex"), json!("USDC")),
        ("dex.chain", venue("base_dex"), json!("base")),
        (
            "dex.settlement_contract",
            venue("base_dex"),
            json!(USDC_BASE.to_string()),
        ),
    ] {
        s.set(name, scope, Some(value), "тест").await.unwrap();
    }
    let token = |t: &str, a: Address| Asset {
        chain: None,
        ticker: t.into(),
        contract: Some(a),
    };
    let usdc = token("USDC", USDC_BASE);
    assert!(settlement_token(&core, &usdc));
    assert!(!settlement_token(&core, &token("WETH", WETH)));
    let r = units(
        &core,
        &VenueId("gate".into()),
        &VenueId("base_dex".into()),
        &usdc,
    );
    assert!(
        r == Ok(UnitRatio::IDENTITY),
        "единицы расчётной монеты — 1:1"
    );
}
