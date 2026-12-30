//! Файл: tests/market_rule_612.rs
//! Что делает: решение 612 — постоянное рынка (код ролей, пара, ленты, слоты) живёт до смены СВОИХ настроек вида
//! (pools/market_rule.rs). На записях публичного узла (tests/data/ladder_path), счёт — все вопросы узлу (Node::asked):
//! • чужая настройка сменилась — фоновое чтение и чтение перед ордером спрашивают ровно столько же, сколько до правки;
//! • своя сменилась — перед ордером отказ «постоянное рынка ещё не прочитано» без единого вопроса, пул ждёт фонового чтения;
//!   фон перечитывает постоянное один раз, дальше — прежний счёт, и чтение перед ордером снова проходит;
//! • лента не заведена (BrownFi): чужая настройка проверку ленты не повторяет;
//! • первый случай после перезапуска: реестр пуст (запись даёт только полное чтение, а оно читает и постоянное) — сделка
//!   отказана до узла.
//!
//! Виды: BrownFi V3, Nabla, Clober V1, Lighter V1, Mangrove. Свой id DEX у каждой сцены: память постоянного — на процесс.
//! Ход одной сцены — tests/ladder_path/rule.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/ladder_path, tests/data/{ladder_path, arbitrum_books_scene_2026-12-23,
//! arbitrum_modules_sim_*}. Моков нет, записи не пополняет.

mod ladder_path;

use alloy_primitives::{Address, U256, address};
use arb::core::types::{Asset, DexRoute, PoolKind, PoolRef, Quote, RouteHop, RouteLeg, RouteMode, Side, TokenTaxes};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::{verify, via::Via};
use ladder_path::overlay::{MODULE, contracts, placed};
use ladder_path::rule::{Case, found, upper};
use ladder_path::scene::{Net, Scene, row};
use ladder_path::{Overlay, node};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const WETH: Address = address!("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1");
const USDC: Address = address!("0xaf88d065e77c8cC2239327C5EDb3A432268e5831");
const USDCE: Address = address!("0xFF970A61A04b1cA14834A43f5dE4533eBDDB5CC8");
const USDT: Address = address!("0xFd086bC7CD5C481DCC9C85ebE478A1C0b69FCbb9");
const RATE_USDC: &str = "0xC6962004f452bE9203591991D15f6b388e09E8D0";
const RATE_USDCE: &str = "0xC31E54c7a869B9FcBEcc14363CF510d1c41fa443";
const RATE_USDT: &str = "0x641C00A822e8b671738d32a431a4Fb6074E5c79d";
const HASHES: &str = "dex.module_runtime_hashes";

/// Сцена Arbitrum на записи `file`: расчётная монета, контракты теста, пул курса WETH.
async fn arbitrum(file: &str, (cash, cash_ticker): (Address, &'static str), overlay: Overlay, rate: &str) -> Scene {
    let place = Place { id: "arb_dex", all: &["bsc_dex", "arb_dex"] };
    let net = Net { place, chain: "arbitrum", chain_id: 42161, gas_mode: "eip1559_l1", block_ms: 250, cash, cash_ticker, wrapped: WETH };
    let s = Scene::new(net, node::start(file, None, overlay).await).await;
    assert!(!s.node.recording(), "тест записей не пополняет");
    s.v3("uniswap_v3_arbitrum", rate, (WETH, cash), 500, 10).await;
    s
}

/// Пара BrownFi V3 `pair` (монета, расчётная) под id DEX `id` на записи `file`. Возвращает: случай и хеш модуля.
async fn brownfi(id: &str, file: &str, pair: &str, (coin, ticker): (Address, &'static str), cash: (Address, &'static str), rate: &str) -> (Case, String) {
    let (overlay, code) = contracts("arbitrum_modules_sim_2026-12-23_533860931", "BrownFiModule", WETH);
    let s = arbitrum(file, cash, overlay, rate).await;
    let more = [
        ("dex.factory_runtime_hash", json!("0x2d89d416b518ad186a506202e8998f516628b80230f8e165dee7ad7c4de45d32")),
        ("dex.router", json!(MODULE)),
        (HASHES, json!([code.to_string()])),
        ("dex.pmm_ladder_usd", json!(["1", "2", "5"])),
        ("dex.pmm_ladder_counter", json!(true)),
        ("dex.oracle_fresh_margin_s", json!(10)),
        ("dex.oracle_amm_search_steps", json!(28)),
    ];
    let family = s.custom(id, &row("arbitrum", "brownfi-v3")["settings"], &more).await;
    (Case(s, found(family, PoolRef::Contract(pair.parse().unwrap()), coin, cash.0), ticker, cash.0), code.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn brownfi_after_a_restart_and_after_settings() {
    let pair = "0x06a32f34fae5068040b8dcd6af41055196f93892";
    let (c, code) = brownfi("brownfi_rule", "brownfi-v3", pair, (WETH, "WETH"), (USDT, "USDT"), RATE_USDT).await;
    // После перезапуска фонового чтения ещё не было: пула нет в реестре — верификация плана отказывает до узла.
    let p = &c.0.parts;
    for (k, v) in [("verify.max_staleness_blocks", json!(1)), ("verify.max_price_drift_pct", json!("5")), ("verify.timeout_ms", json!(600_000)), ("exec.dex_slippage_pct", json!("1"))] {
        c.0.set(k, v).await;
    }
    let q = p.quoting();
    let taxes = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    let v = Via { q: &q, coin: WETH, usdt: USDT, side: Side::Buy, taxes: &taxes, coin_dec: 18, usdt_dec: 6 };
    let names = Names { usdt: (USDT, "USDT"), coin: (WETH, "WETH"), mids: &q.mids, gas: "ETH" };
    let hop = RouteHop { family: c.1.family.id.into(), kind: PoolKind::OraclePmm, pool: c.1.reference.clone(), fee_mode: None };
    let leg = RouteLeg { share: Decimal::ONE, hops: vec![hop], expected_out: Decimal::ONE };
    let plan = Quote {
        venue: p.ctx.venue(),
        asset: Asset { chain: None, ticker: "WETH".into(), contract: Some(WETH) },
        side: Side::Buy,
        qty: Decimal::ONE,
        fillable_qty: Decimal::ONE,
        avg_price: Decimal::ONE,
        costs: Vec::new(),
        route: Some(DexRoute { mode: RouteMode::Graph, legs: vec![leg], block: c.0.node.block, gas_units: 0, executable: true, exec_note: None }),
        signal_route: None,
        pick: None,
        at: chrono::Utc::now(),
        cash: arb::core::types::Cash::Base,
        raw: None,
    };
    let was = c.0.node.asked();
    let Err(e) = verify::run(&v, &names, &plan, U256::from(100_000_000u64), Decimal::TWO).await else { panic!("сделка по непрочитанному пулу") };
    assert!(e.message.contains("не в реестре") && c.0.node.asked() == was, "{}", e.message);

    let other = format!("0x{}", "11".repeat(32));
    c.run(("dex.vault", json!(USDC)), (HASHES, json!([code, other]))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn brownfi_missing_feed_outlives_foreign_settings() {
    let (wbtc, pair) = (address!("0x2f2a2543B76A4166549F7aaB2e75Bef0aefC5B0f"), "0x6a06834df5bd2321bf892a1fbcb964467d3c17d7");
    let (c, code) = brownfi("brownfi_rule_nofeed", "brownfi-nofeed", pair, (wbtc, "WBTC"), (USDC, "USDC"), RATE_USDC).await;
    c.0.put(&c.1, c.2, c.3).await;
    let (_, warm) = c.background().await;
    c.set("check.probe_usdt", Scope::Venue("arb_dex".into()), json!("4")).await;
    assert_eq!(c.background().await.1, warm, "чужая настройка: лента спрошена снова");
    c.set(HASHES, Scope::Dex(c.1.family.id.into()), json!([code, format!("0x{}", "11".repeat(32))])).await;
    assert!(c.background().await.1 > warm, "своя настройка: лента не спрошена");
    assert_eq!(c.background().await.1, warm);
    c.0.node.finish("решение 612");
}

#[tokio::test(flavor = "multi_thread")]
async fn nabla_after_settings() {
    let (weth, btc) = (address!("0x4200000000000000000000000000000000000006"), address!("0xcbB7C0000aB88B473b1f5aFd9ef808440eed33Bf"));
    let usdc = address!("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
    let router = address!("0x791Fee7b66ABeF59630943194aF17B029c6F487B");
    let place = Place { id: "base_dex", all: &["bsc_dex", "base_dex"] };
    let net = Net { place, chain: "base", chain_id: 8453, gas_mode: "op_stack_eip1559", block_ms: 2000, cash: usdc, cash_ticker: "USDC", wrapped: weth };
    let (overlay, code) = contracts("arbitrum_modules_sim_2026-12-23_base", "NablaModule", weth);
    let s = Scene::new(net, node::start("nabla", None, overlay).await).await;
    s.v3("uniswap-v3-base", "0xd0b53D9277642d899DF5C87A3966A349A798F224", (weth, usdc), 500, 10).await;
    s.v3("uniswap-v3-base", "0x10648ba41b8565907cfa1496765fa4d95390aa0d", (address!("0x2Ae3F1Ec7F1F5012CFEab0185bfc7aa3cf0DEc22"), weth), 500, 10).await;
    let more = [
        ("dex.factory", json!("0xd24d145f5E351de52934A7E1f8cF55b907E67fFF")),
        ("dex.factory_runtime_hash", json!("0x8b07121244c78224dbed8cada0a3584a00dec391f1d7de70e2b4e2f8eb6415c8")),
        ("dex.pmm_pool", json!(router)),
        ("dex.oracle", json!("0x67fd9a4a1ae2362616757f0c616fd103c55d1d25")),
        ("dex.router", json!(MODULE)),
        (HASHES, json!([code.to_string()])),
        ("dex.pmm_ladder_usd", json!(["1", "2", "3"])),
        ("dex.pmm_ladder_counter", json!(true)),
        ("dex.oracle_fresh_margin_s", json!(10)),
    ];
    let family = s.custom("nabla_rule", &row("arbitrum", "nabla")["settings"], &more).await;
    let pair = PoolRef::Multi { contract: router, token0: btc.min(weth), token1: btc.max(weth) };
    let f = found(family, pair, btc, weth);
    let own = json!([code.to_string(), format!("0x{}", "11".repeat(32))]);
    Case(s, f, "cbBTC", weth).run(("dex.vault", json!(usdc)), (HASHES, own)).await;
}

/// Книга сцены `name` (tests/data/arbitrum_books_scene_2026-12-23): хеши модуля шага для её постоянного — чужая настройка,
/// `own` — своя.
async fn book(name: &str, dex: &str, (coin, ticker): (Address, &'static str), cash: (Address, &'static str), rate: &str, own: &str) {
    let doc: Value = serde_json::from_str(include_str!("data/arbitrum_books_scene_2026-12-23/scene.json")).unwrap();
    let rec = doc["scenes"].as_array().unwrap().iter().find(|s| s["name"] == name).expect(name);
    let case = &rec["cases"][0];
    let module = case["names"].as_array().unwrap().iter().position(|n| n == "module").unwrap();
    let (overlay, code) = placed(case["node1"][module]["data"].as_str().unwrap().to_string(), WETH);
    let s = arbitrum(&format!("book-{name}"), cash, overlay, rate).await;
    s.set("dex.load_batch", json!(16)).await;
    let base = &row("arbitrum", dex)["settings"];
    let family = s.custom(&format!("{name}_rule"), base, &[("dex.router", json!(MODULE)), (HASHES, json!([code.to_string()]))]).await;
    let (token0, token1) = (coin.min(cash.0), coin.max(cash.0));
    let f = found(family, PoolRef::Multi { contract: rec["market"].as_str().unwrap().parse().unwrap(), token0, token1 }, coin, cash.0);
    let foreign = json!([code.to_string(), format!("0x{}", "11".repeat(32))]);
    Case(s, f, ticker, cash.0).run((HASHES, foreign), (own, upper(&base[own]))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clober_after_settings() {
    book("clober_v11", "clober-v1", (USDC, "USDC"), (USDT, "USDT"), RATE_USDT, "dex.factory_runtime_hash").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lighter_after_settings() {
    book("lighter", "lighter-v1", (WETH, "WETH"), (USDCE, "USDC"), RATE_USDCE, "dex.quoter_runtime_hash").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mangrove_after_settings() {
    book("mangrove", "mangrove", (WETH, "WETH"), (USDC, "USDC"), RATE_USDC, "dex.quoter_runtime_hash").await;
}
