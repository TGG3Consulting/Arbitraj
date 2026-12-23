//! Файл: tests/ladder_path_launch.rs
//! Что делает: решение 605 — сквозной путь остальных видов «лесенка квотера без своей цены» на записи публичного узла
//! (загрузка → крючок → сверка с квотером → проба → допуск, настройки лесенки — из строк справочника):
//! • launch_o1 (VVV-пара), launch_o1_wrapped (модуль — код архива), launch_baseline — Base; launch_baseline — Ethereum;
//! • launch_index — квотер откатывает все пулы справочника: к сделке не допущены, причина;
//! • angstrom_l1 — проба и сделка требуют подписи узла Angstrom на свой блок (wss), на записи её нет: не допущен;
//! • не задана dex.pmm_ladder_usd или dex.pmm_ladder_counter — причина называет настройку.
//!
//! Кто вызывает: cargo test; запись — ladder-record.yml (ARB_LADDER_RECORD).
//! От чего зависит: tests/ladder_path, tests/data/ladder_path, архив o1_wrapped_base_wallets. Моков нет.

mod ladder_path;

use alloy_primitives::{Address, address};
use arb::core::types::{PoolState, Side};
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::pools::registry::Entry;
use ladder_path::overlay::{MODULE, placed};
use ladder_path::path::launch;
use ladder_path::scene::{Net, Scene, row};
use ladder_path::{Overlay, node};
use serde_json::{Value, json};

const USDC: Address = address!("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
const WETH: Address = address!("0x4200000000000000000000000000000000000006");
const CBBTC: Address = address!("0xcbB7C0000aB88B473b1f5aFd9ef808440eed33Bf");
const VVV: Address = address!("0xacfE6019Ed1A7Dc6f7B508C02d1b04ec88cC21bf");
const L1_WETH: Address = address!("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2");
const L1_USDT: Address = address!("0xdAC17F958D2ee523a2206206994597C13D831ec7");
const L1_USDC: Address = address!("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const MULTICALL3: &str = "0xca11bde05977b3631167028862be2a173976ca11";
const NOTE: &str = "публичный узел, только чтение; решение 605";

/// Сцена Base с пулами курса WETH/USDC и источника WETH (cbETH/WETH).
async fn base(name: &str, overlay: Overlay) -> Scene {
    let net = Net {
        place: Place { id: "base_dex", all: &["bsc_dex", "base_dex"] },
        chain: "base",
        chain_id: 8453,
        gas_mode: "op_stack_eip1559",
        block_ms: 2000,
        cash: USDC,
        cash_ticker: "USDC",
        wrapped: WETH,
    };
    let s = Scene::new(net, node::start(name, None, overlay).await).await;
    s.v3("uniswap-v3-base", "0xd0b53D9277642d899DF5C87A3966A349A798F224", (WETH, USDC), 500, 10).await;
    s.v3("uniswap-v3-base", "0x10648ba41b8565907cfa1496765fa4d95390aa0d", (address!("0x2Ae3F1Ec7F1F5012CFEab0185bfc7aa3cf0DEc22"), WETH), 500, 10).await;
    s
}

/// Сцена Ethereum: расчётная монета, пул V3 её курса к WETH (0,05 %) и источник WETH (cbETH/WETH).
async fn ethereum(name: &str, (cash, cash_ticker): (Address, &'static str), rate: &str) -> Scene {
    let net = Net {
        place: Place { id: "eth_dex", all: &["bsc_dex", "eth_dex"] },
        chain: "ethereum",
        chain_id: 1,
        gas_mode: "ethereum_eip1559",
        block_ms: 12_000,
        cash,
        cash_ticker,
        wrapped: L1_WETH,
    };
    let s = Scene::new(net, node::start(name, None, Overlay::new()).await).await;
    s.v3("uniswap_v3", rate, (L1_WETH, cash), 500, 10).await;
    s.v3("uniswap_v3", "0x840DEEEF2f115Cf50DA625F7368C24af6fE74410", (address!("0xBe9895146f7AF43049ca1c1AE358B0541Ea49704"), L1_WETH), 500, 10).await;
    s
}

/// Пулы строки справочника `dex`, чей ключ содержит `part` (адрес монеты или крючка), с монетой `coin` (None — не
/// встречный токен ключа) и встречным `counter`; настройки — строки справочника и `more`. Паника — пул не прочитан.
async fn pools(s: &Scene, dex: &str, part: &str, counter: &[Address], more: &[(&str, Value)]) -> Vec<Entry> {
    let family = s.dex(dex, more).await;
    let cfg = row(s.net.chain, dex)["settings"].clone();
    let manager = cfg["dex.pool_manager"].as_str().unwrap().parse().unwrap();
    let mut out = Vec::new();
    let keys = cfg["dex.launch_pool_keys"].as_array().unwrap().iter().filter_map(|k| k.as_str());
    for key in keys.filter(|k| k.to_lowercase().contains(part)) {
        let mut f = launch(family, manager, key);
        if f.token0.is_zero() {
            f.token0 = s.net.wrapped; // пара нативной монеты у launch_o1_wrapped — с обёрткой (launch_market.rs currencies)
        }
        let other = *counter.iter().find(|c| **c == f.token0 || **c == f.token1).expect("встречного нет в ключе");
        f.coin = if f.token0 == other { f.token1 } else { f.token0 };
        out.push(s.put(&f, dex, other).await);
    }
    assert!(!out.is_empty(), "{dex}: ключа нет");
    out
}

/// Весь путь единственного пула. Паника — шаг не пройден.
async fn walk(s: &Scene, dex: &str, part: &str, counter: Address, more: &[(&str, Value)]) {
    let list = pools(s, dex, part, &[counter], more).await;
    println!("{dex}: газ {:?}", s.walk(&list[0]).await);
    s.node.finish(NOTE);
}

#[tokio::test(flavor = "multi_thread")]
async fn o1_reaches_the_deal() {
    let s = base("o1", Overlay::new()).await;
    s.middle(VVV, "VVV").await;
    // Второй пул с VVV: у первого (…165be301) квотер откатывает продажу любой купленной суммы (23.12.2026).
    s.v3("uniswap-v3-base", "0x67a11022b7b6ed66f81233f6c8ed6e48f7826530", (VVV, USDC), 3000, 60).await;
    s.v3("uniswap-v3-base", "0x8eaf39189c73819d3949cab2b1a7afce8e3ba0d9", (WETH, VVV), 3000, 60).await;
    walk(&s, "o1-launchpad", "b200000000000000000000334e81c5bf698bdc01", VVV, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn o1_wrapped_reaches_the_deal() {
    let file = std::fs::File::open("tests/data/first_run_dex_2026-11-26/o1_wrapped_base_wallets.json.gz").unwrap();
    let archive: Value = serde_json::from_reader(flate2::read::GzDecoder::new(file)).unwrap();
    let (overlay, _) = placed(archive["module"]["runtime"].as_str().unwrap().to_string(), WETH);
    let s = base("o1-wrapped", overlay).await;
    // Модуль архива построен для крючка 0x1f91…2acc — пул этого крючка с нативной монетой.
    walk(&s, "o1-launchpad-wrapped", "b200000000000000000000c6c52211df918b5d01", WETH, &[("dex.router", json!(MODULE))]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn baseline_base_reaches_the_deal() {
    let s = base("baseline-base", Overlay::new()).await;
    s.middle(CBBTC, "cbBTC").await;
    s.set("dex.multicall3", json!(MULTICALL3)).await;
    s.v3("uniswap-v3-base", "0xfbb6eed8e7aa03b138556eedaf5d271a5e1e43ef", (CBBTC, USDC), 500, 10).await;
    s.v3("uniswap-v3-base", "0x233571eae953d9d59eefc0769f71dc19287ddccb", (WETH, CBBTC), 10_000, 200).await;
    walk(&s, "baseline-base", "4082b90beba6935c7718497165557106e43a6ac6", CBBTC, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn baseline_ethereum_reaches_the_deal() {
    let s = ethereum("baseline-ethereum", (L1_USDT, "USDT"), "0x11b815efB8f581194ae79006d24E0d814B7697F6").await;
    s.set("dex.multicall3", json!(MULTICALL3)).await;
    walk(&s, "baseline-ethereum", "9fdbde76236998dc2836fe67a9954ede456a1d63", L1_WETH, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn index_quoter_refuses_every_pool() {
    let s = base("index", Overlay::new()).await;
    let list = pools(&s, "bankr-index-base", "", &[USDC, WETH], &[]).await;
    println!("bankr-index-base: пулов {}, блок {}", list.len(), s.node.block);
    for e in &list {
        for side in [Side::Buy, Side::Sell] {
            assert!(s.refusal(e, side).await.contains("пустой пул"), "у пула есть лесенка — нужен сквозной тест пути");
        }
    }
    s.node.finish(NOTE);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/angstrom.json.gz"]
async fn angstrom_without_attestation_is_not_traded() {
    let s = ethereum("angstrom", (L1_USDC, "USDC"), "0x88e6A0c2dDD26FEEb64F039a2c41296FcB3f5640").await;
    let list = pools(&s, "angstrom-ethereum", "a0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", &[L1_USDC], &[]).await;
    let PoolState::OraclePmm(d) = &list[0].pool.state else { panic!("состояние — не лесенка") };
    // Подпись на блок есть не всегда: в одном блоке квотер отвечает и без неё, в другом откатывает любую сумму.
    println!("angstrom-ethereum: блок {}, точек {} / {}", s.node.block, d.ladder_quote_in.len(), d.ladder_base_in.len());
    let want = if d.ladder_quote_in.is_empty() && d.ladder_base_in.is_empty() { "пустой пул" } else { "влияние крючка ещё не измерено" };
    for side in [Side::Buy, Side::Sell] {
        let why = s.refusal(&list[0], side).await;
        assert!(why.contains(want), "{why}");
    }
    s.node.finish(NOTE);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_ladder_settings_are_named() {
    let s = base("unset", Overlay::new()).await;
    let usd = pools(&s, "umia-base", "56ab53b77f07da3af732150e8aec4783eb5bba7d", &[USDC], &[("dex.pmm_ladder_usd", Value::Null)]).await;
    assert!(s.refusal(&usd[0], Side::Buy).await.contains("не задана dex.pmm_ladder_usd"));
    let counter = pools(&s, "bankr", "3722264ab15a1dfce5a5af89e6547f7949a8aba3", &[WETH], &[("dex.pmm_ladder_counter", json!(false))]).await;
    assert!(s.refusal(&counter[0], Side::Buy).await.contains("нужна dex.pmm_ladder_counter = да"));
    s.node.finish(NOTE);
}
