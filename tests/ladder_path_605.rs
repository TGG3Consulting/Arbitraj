//! Файл: tests/ladder_path_605.rs
//! Что делает: решение 605 — сквозной путь видов «лесенка квотера без своей цены» на записи публичного узла: загрузка →
//! не «пустой пул» → влияние крючка → сверка с квотером → проба налога и газа → допуск стороны к котировке и сделке.
//! До решения quote/emptiness.rs и quote/depth_band.rs останавливали launch_* на первом же шаге.
//! Пулы: umia-base (UMIA/USDC, launch_umia) и bankr (LFI/WETH, launch_doppler) сети Base, закреплённый блок записи.
//! Кто вызывает: cargo test; запись — ladder-record.yml (ARB_LADDER_RECORD).
//! От чего зависит: tests/ladder_path (узел и сцена), tests/data/ladder_path. Моков нет.

mod ladder_path;

use alloy_primitives::{Address, address};
use arb::venues::bsc_dex::ctx::Place;
use ladder_path::node;
use ladder_path::path::launch;
use ladder_path::scene::{Net, Scene, row};
use serde_json::json;

const USDC: Address = address!("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
const WETH: Address = address!("0x4200000000000000000000000000000000000006");
const UMIA: Address = address!("0x56ab53b77f07da3af732150e8aec4783eb5bba7d");
/// LFI/WETH: покупка на 100 USD сдвигает цену на 0,08 %, продажа — на столько же (замер 23.12.2026) — глубокий пул.
const LFI: Address = address!("0x3722264ab15a1dfce5a5af89e6547f7949a8aba3");
/// Источник WETH пробы — пул V3 cbETH/WETH 0,05 %: ≈ 3 WETH в полосе ±2 % (замер 23.12.2026). У пулов cbBTC/WETH полоса
/// (500+ WETH) глубже, чем принимает пул курса WETH/USDC, — их глубина в USD не считается, источником они не годятся.
const CBETH: Address = address!("0x2Ae3F1Ec7F1F5012CFEab0185bfc7aa3cf0DEc22");

fn base() -> Net {
    Net {
        place: Place { id: "base_dex", all: &["bsc_dex", "base_dex"] },
        chain: "base",
        chain_id: 8453,
        gas_mode: "op_stack_eip1559",
        block_ms: 2000,
        cash: USDC,
        cash_ticker: "USDC",
        wrapped: WETH,
    }
}

/// Путь пула launch_* строки `dex`: ключ справочника с токеном `coin`, встречный `counter`. Паника — шаг не пройден.
async fn path(name: &str, dex: &str, coin: Address, counter: Address, unlimited: bool) {
    let s = Scene::new(base(), node::start(name, None, Default::default()).await).await;
    s.set("dex.approve_unlimited", json!(unlimited)).await;
    s.v3("uniswap-v3-base", "0xd0b53D9277642d899DF5C87A3966A349A798F224", (WETH, USDC), 500, 10).await;
    s.v3("uniswap-v3-base", "0x10648ba41b8565907cfa1496765fa4d95390aa0d", (CBETH, WETH), 500, 10).await;
    let cfg = row("base", dex)["settings"].clone();
    let family = s.dex(dex, &[]).await;
    let want = format!("{:x}", coin);
    let raw = cfg["dex.launch_pool_keys"].as_array().unwrap().iter().filter_map(|k| k.as_str());
    let manager = cfg["dex.pool_manager"].as_str().unwrap().parse().unwrap();
    let mut done = 0;
    for mut f in raw.filter(|k| k.to_lowercase().contains(&want)).map(|k| launch(family, manager, k)).take(1) {
        f.coin = coin;
        let e = s.put(&f, dex, counter).await;
        let gas = s.walk(&e).await;
        println!("{dex}: газ {gas:?}");
        done += 1;
    }
    assert_eq!(done, 1, "{dex}: ключа с монетой нет");
    s.node.finish("публичный узел Base, только чтение; решение 605");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/umia-base.json.gz"]
async fn umia_reaches_the_deal() {
    path("umia-base", "umia-base", UMIA, USDC, true).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/bankr.json.gz"]
async fn bankr_reaches_the_deal() {
    path("bankr", "bankr", LFI, WETH, true).await;
}

/// dex.approve_unlimited = нет: токен Doppler сам даёт Permit2 разрешение — approve не нужен (wallet/approve_sim.rs).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/bankr-limited.json.gz"]
async fn bankr_reaches_the_deal_with_limited_approve() {
    path("bankr-limited", "bankr", LFI, WETH, false).await;
}
