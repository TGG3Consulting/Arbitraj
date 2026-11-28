//! Файл: tests/bsc_dex_sim_step.rs
//! Что делает: аудит settle-node п. 5 — (1) шаг времени симулированного блока — настройка площадки DEX
//! dex.sim_block_step_s (check/sim_base.rs step, Base::timed): не задана — NotConfigured (симуляции со временем нет),
//! задана у base_dex — своё значение, у bsc_dex — своё; (2) номера сетей источников одной сети берутся из профиля
//! (profile_chain.rs: BASE и ETHEREUM — те же 8453 и 1, что были зашиты; chainId — значения протоколов, EIP-155 и
//! https://docs.base.org/get-started/connect-to-base, источники settings/evm_profiles.rs). Сеть не нужна.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{check::sim_base, profile_chain, ctx}, tests/native_common.

mod native_common;

use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::sim_base::{self, Base};
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::profile_chain;
use serde_json::json;

#[tokio::test]
async fn sim_step_is_venue_setting() {
    let mut ctx = native_common::ctx("sim-step").await;
    ctx.place = Place {
        id: "base_dex",
        all: &["bsc_dex", "base_dex"],
    };
    let e = sim_base::step(&ctx).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotConfigured, "{}", e.message);
    assert!(e.message.contains(sim_base::STEP), "{}", e.message);
    for (v, s) in [("bsc_dex", 1), ("base_dex", 2)] {
        ctx.settings
            .set(
                sim_base::STEP,
                Scope::Venue(v.into()),
                Some(json!(s)),
                "тест",
            )
            .await
            .unwrap();
    }
    assert_eq!(sim_base::step(&ctx).unwrap(), 2);
    assert_eq!(
        Base::timed(10, 1_000, sim_base::step(&ctx).unwrap()),
        Base {
            number: 10,
            time: Some(1_002)
        }
    );
    ctx.place = Place::BSC;
    assert_eq!(sim_base::step(&ctx).unwrap(), 1);
}

#[test]
fn profile_chain_ids_are_unchanged() {
    assert_eq!(profile_chain::BASE, 8453);
    assert_eq!(profile_chain::ETHEREUM, 1);
}
