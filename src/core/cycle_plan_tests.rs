//! Файл: core/cycle_plan_tests.rs
//! Что проверяет: аудит Base/Ethereum (решение арбитра 28.11.2026): план цикла DEX ↔ DEX на Base (venue.quote_asset =
//! USDC, задан dex.settlement_contract) больше не отказывает «Для USDC/USDT требуется отдельная конверсия на исходной
//! бирже» — денежный круг к циклу не относится. Базовые монеты — WETH и USDC Base (адреса из записанных
//! tests/data/base_dex_read_2026-11-28.json и tests/data/bingx_2026-11-21, как cash_same_tests.rs). Котировки цикла у
//! ядра без адаптера нет: проверяется, что план проходит бывшую проверку и доходит до следующего шага (порог
//! dex_dex.min_profit_usd не задан — честная причина), полный план с котировкой — в тестах адаптера.
//! Кто вызывает: cargo test.
//! От чего зависит: cycle_plan.rs, test_core.rs.

use alloy_primitives::{Address, address};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::{DexCycle, VenueId};
use crate::settings::value::Scope;

const USDC_BASE: Address = address!("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913");
const WETH_BASE: Address = address!("0x4200000000000000000000000000000000000006");

fn cycle(base: Address, ticker: &str) -> DexCycle {
    DexCycle {
        venue: VenueId("base_dex".into()),
        base,
        base_ticker: ticker.into(),
        input: Decimal::ONE,
        output: Decimal::ONE,
        gross_profit: Decimal::ZERO,
        gas_units: 0,
        gas_bnb: Decimal::ZERO,
        tip_bnb: Decimal::ZERO,
        bnb_cost: Decimal::ZERO,
        bnb_cost_in_base: None,
        net_profit: None,
        hops: vec![],
        executable: true,
        exec_note: None,
        block: 0,
        flash: None,
    }
}

#[tokio::test]
async fn base_cycle_is_not_refused_by_settlement_currency() {
    let path = std::env::temp_dir().join(format!(
        "arb-cycle-plan-base-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&path).unwrap();
    let core = crate::core::test_core::open(&path).await;
    let s = core.inner.deps.settings.clone();
    let venue = |v: &str| Scope::Venue(v.into());
    for (name, scope, value) in [
        ("venue.quote_asset", venue("base_dex"), json!("USDC")),
        ("dex.chain", venue("base_dex"), json!("base")),
        ("dex.net_currency", venue("base_dex"), json!("USDC")),
        (
            "dex.settlement_contract",
            venue("base_dex"),
            json!(USDC_BASE.to_string()),
        ),
    ] {
        s.set(name, scope, Some(value), "тест").await.unwrap();
    }
    for c in [cycle(WETH_BASE, "WETH"), cycle(USDC_BASE, "USDC")] {
        let e = super::plan(&core, &c, Some(Decimal::from(10)))
            .await
            .unwrap_err();
        assert!(!e.contains("отдельная конверсия"), "{e}");
        assert!(e.contains("dex_dex.min_profit_usd"), "{e}");
    }
}

/// Решение 667: деньги сделок с биржами в монете базы уменьшают бюджет круга, пока у пары «DEX ↔ DEX» нет своего предела на монету;
/// потолок займа — своя настройка площадки, круги за свои деньги её не читают.
#[tokio::test]
async fn circle_budget_and_loan_ceiling_are_their_own() {
    let core = crate::core::dexdex_flash_tests::core("apart667").await;
    *crate::core::engine::wr(&core.inner.kinds) = vec![(VenueId("base_dex".into()), crate::gateway::contract::VenueKind::Dex)];
    let s = core.inner.deps.settings.clone();
    s.venue_kinds().set([("base_dex".to_string(), crate::gateway::contract::VenueKind::Dex)]);
    let (venue, pair) = (Scope::Venue("base_dex".into()), Scope::VenueDir("dex_dex".into()));
    let set = async |n: &str, sc: &Scope, v: Option<u32>| {
        s.set(n, sc.clone(), v.map(|v| json!(v)), "тест").await.unwrap();
    };
    s.set("dex.chain", venue.clone(), Some(json!("base")), "тест").await.unwrap();
    set("money.max_per_trade_usd", &Scope::Global, Some(50)).await;
    set("money.max_per_coin_usd", &Scope::Global, Some(100)).await;
    let (c, v) = (cycle(WETH_BASE, "WETH"), VenueId("base_dex".into()));
    let asset = super::direction(&core, &c).unwrap().asset;
    crate::core::engine::lk(&core.inner.exposure).per_coin.insert(asset, Decimal::from(80));
    let own = || super::limits(&core, &c, &v).unwrap();
    let loan = || crate::core::cycle_plan_flash::limits(&core, &c, &v).unwrap();
    assert_eq!((own(), loan()), (Decimal::from(20), Decimal::from(50)));
    set("dex_dex.loan_max_usd", &venue, Some(1_000_000)).await;
    assert_eq!((own(), loan()), (Decimal::from(20), Decimal::from(1_000_000)));
    set("money.max_per_coin_usd", &pair, Some(40)).await;
    assert_eq!(own(), Decimal::from(40), "свой предел на монету");
    set("dex_dex.loan_max_usd", &venue, None).await;
    assert_eq!(loan(), Decimal::from(50));
}
