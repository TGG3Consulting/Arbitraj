//! Файл: tests/universe_select_window_640.rs
//! Что делает: замечание критика к 640-1 — проход кругов сверил ждущий круг с прежним набором проверок (круг в нём был) и не позвонил, а
//! отбор тут же поставил новый набор, без этого круга. Отбор берёт такой круг сам, в начале ожидания (Chosen::until), а не через проход.
//! Пулы — записи tests/data/routes_2026-10-29, сверки ни у одного нет: круги через них ждут проверки.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{pools, quote}.

mod route_common;

use std::collections::HashSet;
use std::time::Duration;

use alloy_primitives::U256;
use serde_json::json;
use tokio::sync::mpsc;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{universe_pools, universe_select_wait};
use arb::venues::bsc_dex::quote::cycle_scan_uni;
use arb::venues::bsc_dex::tokens_universe;
use route_common::*;

const GAS: u64 = 1_000_000_000;

#[tokio::test]
async fn a_circle_missed_by_the_bell_is_taken_at_the_start_of_the_wait() {
    let p = Parts::new(ctx().await);
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex.settlement_contract", json!(format!("{USDT:#x}"))),
        ("dex_dex.base_tokens", json!([format!("{USDT:#x}")])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(1)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(10)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
        ("dex.verify_retry_s", json!(900)), // Звонок, даже будь он, до конца теста ничего бы не добавил.
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    let u = p.universe();
    u.tokens.sync(Some(&p.tokens), &tokens_universe::anchor(&p.ctx));
    [CAKE, USDT, WBNB, BTCB].iter().for_each(|t| u.tokens.remember_decimals(*t, 18));
    let (out, _events) = mpsc::channel(4096);
    let env = universe_pools::build(&p, &u, out, None);
    let got = load("tests/data/routes_2026-10-29");
    u.reg.put(v3(&got, "CAKE-USDT pcs_v3", true, 50, 2500, (-3, 3), CAKE_USDT_PCS, CAKE, USDT));
    u.reg.put(v3(&got, "CAKE-USDT uni_v3", false, 60, 3000, (-3, 3), CAKE_USDT_UNI, CAKE, USDT));
    // Все шесть пулов записи: круг из двух первых перебор отсекает — обе комиссии, выйти больше единицы он не может (cycle_enum.rs walk).
    u.reg.put(v3(&got, "CAKE-WBNB pcs_v3", true, 50, 2500, (-8, -2), CAKE_WBNB_PCS, CAKE, WBNB));
    u.reg.put(v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT));
    u.reg.put(v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE));
    u.reg.put(v3(&got, "BTCB-WBNB pcs_v3", true, 10, 500, (15, 21), BTCB_WBNB_PCS, BTCB, WBNB));
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(U256::from(GAS));
    cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
    let (pools, tokens) = u.scan.lock().await.subjects();
    assert!(!pools.is_empty(), "сцена: круг, ждущий проверки, не найден");

    // Проход сверился с набором, где круг есть, — звонка нет; и сразу набор другой.
    u.selected.set(pools.clone(), tokens.clone());
    universe_select_wait::tell(&u).await;
    u.selected.set(HashSet::new(), HashSet::new());
    let mut chosen = universe_select_wait::Chosen::default();
    let next = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        true
    };
    assert!(chosen.until(&env, &u, next).await);
    assert!(u.selected.holds(&pools, &tokens), "круг ждёт следующего прохода");
}
