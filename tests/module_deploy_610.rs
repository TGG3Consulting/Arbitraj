//! Файл: tests/module_deploy_610.rs
//! Что делает: решение 610 — модуль рынка, стоящий в сети, записывается только после сверки кода, и без него DEX не
//! подключается (families::classify). Узел — запись публичного узла Arbitrum (tests/data/ladder_path/brownfi-v3), модуль —
//! его код из записи симуляции создания (ladder_path/overlay.rs): размещённого модуля в сети ещё нет.
//! Кто вызывает: cargo test. От чего зависит: tests/ladder_path, exec/module/deploy.rs. Моков нет.

mod ladder_path;

use alloy_primitives::{Address, address};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::exec::module::deploy;
use arb::venues::bsc_dex::pools::families;
use ladder_path::node;
use ladder_path::overlay::{EXECUTOR, MODULE, contracts};
use ladder_path::scene::{Net, Scene, row};
use serde_json::{Value, json};

const WETH: Address = address!("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1");
const USDT: Address = address!("0xFd086bC7CD5C481DCC9C85ebE478A1C0b69FCbb9");
const DEX: &str = "brownfi_v3_module@arbitrum";

#[tokio::test(flavor = "multi_thread")]
async fn only_a_verified_module_connects_the_dex() {
    let (overlay, hash) = contracts("arbitrum_modules_sim_2026-12-23_533860931", "BrownFiModule", WETH);
    let net = Net {
        place: Place { id: "arb_dex", all: &["bsc_dex", "arb_dex"] },
        chain: "arbitrum",
        chain_id: 42161,
        gas_mode: "eip1559_l1",
        block_ms: 250,
        cash: USDT,
        cash_ticker: "USDT",
        wrapped: WETH,
    };
    let s = Scene::new(net, node::start("brownfi-v3", Some(533_860_931), overlay).await).await;
    let ctx = &s.parts.ctx;
    let mut cfg = row("arbitrum", "brownfi-v3")["settings"].clone();
    for (name, value) in [
        ("dex.pool_enabled", json!(true)),
        ("dex.pmm_ladder_usd", json!(["1", "2", "5"])),
        ("dex.oracle_fresh_margin_s", json!(10)),
        ("dex.oracle_amm_search_steps", json!(28)),
    ] {
        cfg[name] = value;
    }
    for (name, value) in cfg.as_object().unwrap() {
        ctx.settings.set(name, Scope::Dex(DEX.into()), Some(value.clone()), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
    let get = |name: &str| ctx.settings.get_exact(name, &Scope::Dex(DEX.into()));
    let why = families::classify(ctx, DEX).unwrap_err();
    assert!(why.contains("dex.router"), "{why}");

    let wrong = deploy::record(ctx, DEX, EXECUTOR.parse().unwrap()).await.unwrap_err();
    assert_eq!(wrong.code, ErrorCode::InvalidAddress, "{}", wrong.message);
    assert_eq!((get("dex.router"), get("dex.module_runtime_hashes")), (None::<Value>, None));

    let done = deploy::record(ctx, DEX, MODULE.parse().unwrap()).await.unwrap_or_else(|e| panic!("{}", e.message));
    println!("{}", done.text);
    assert!(done.saved && done.chain.is_none());
    assert_eq!(get("dex.router"), Some(json!(MODULE)));
    assert_eq!(get("dex.module_runtime_hashes"), Some(json!([format!("{hash:#x}")])));
    families::classify(ctx, DEX).unwrap_or_else(|e| panic!("с модулем DEX не подключается: {e}"));

    let again = deploy::record(ctx, DEX, MODULE.parse().unwrap()).await.unwrap_err();
    assert!(again.message.contains("уже записан"), "{}", again.message);
}
