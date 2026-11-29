//! Файл: tests/bsc_dex_sim_step.rs
//! Что делает: аудит settle-node п. 5 — (1) шаг времени симулированного блока (check/sim_base.rs step, Base::timed) —
//! из интервала блока сети площадки dex.block_interval_ms (ctx_block.rs Ctx::next_block, max_s = ⌈I/1000⌉ с):
//! bsc_dex без настройки — 1 с (прежнее); base_dex без настройки — NotConfigured; Base 200 мс — 1 с; Ethereum
//! 12000 мс — 12 с (интервалы — советы FIRST_RUN по записям: Base 431 999 блоков за 86 399 с,
//! tests/data/first_run_dex_2026-11-26/baibai_volume_base.json; Ethereum — слот 12 с); (2) номера сетей источников
//! одной сети — из профиля (profile_chain.rs: BASE и ETHEREUM — те же 8453 и 1, что были зашиты). Сеть не нужна.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{check::sim_base, ctx_block, profile_chain, ctx}, tests/native_common.

mod native_common;

use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::sim_base::{self, Base};
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::ctx_block::BLOCK_INTERVAL;
use arb::venues::bsc_dex::profile_chain;
use serde_json::json;

#[tokio::test]
async fn sim_step_follows_block_interval() {
    let mut ctx = native_common::ctx("sim-step").await;
    assert_eq!(
        sim_base::step(&ctx).unwrap(),
        1,
        "bsc_dex без настройки — прежнее"
    );
    let all: &'static [&'static str] = &["bsc_dex", "base_dex", "eth_dex"];
    ctx.place = Place {
        id: "base_dex",
        all,
    };
    let e = sim_base::step(&ctx).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotConfigured, "{}", e.message);
    assert!(e.message.contains(BLOCK_INTERVAL), "{}", e.message);
    for (v, ms) in [("base_dex", 200), ("eth_dex", 12_000)] {
        ctx.settings
            .set(
                BLOCK_INTERVAL,
                Scope::Venue(v.into()),
                Some(json!(ms)),
                "тест",
            )
            .await
            .unwrap();
    }
    assert_eq!(sim_base::step(&ctx).unwrap(), 1);
    ctx.place = Place { id: "eth_dex", all };
    assert_eq!(sim_base::step(&ctx).unwrap(), 12);
    assert_eq!(
        Base::timed(10, 1_000, sim_base::step(&ctx).unwrap()),
        Base {
            number: 10,
            time: Some(1_012)
        }
    );
}

#[test]
fn profile_chain_ids_are_unchanged() {
    assert_eq!(profile_chain::BASE, 8453);
    assert_eq!(profile_chain::ETHEREUM, 1);
}
