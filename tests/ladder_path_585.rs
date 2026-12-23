//! Файл: tests/ladder_path_585.rs
//! Что делает: решение 585 ч. 4 (критика 6e663c336, Б1) — сквозной путь новых видов на записи публичного узла: загрузка →
//! не «пустой пул» → сверка с квотером → проба налога и газа → допуск стороны к котировке и сделке:
//! • brownfi_v3_module — пара WETH/USDT Arbitrum, блок 533860931 (цена Pyth обновлена в этом же блоке);
//! • brownfi_v2_module — пара WETH/USDC, тот же блок: цена Pyth мёртвая — лесенки нет, сделка не допущена;
//! • brownfi_v3_module — пара WBTC/USDC: лента USDC не заведена у Pyth — своя причина, узел второй раз не спрашивается;
//! • nabla_module — cbBTC/WETH сети Base (у роутера Arbitrum торгуемой пары нет — tests/data/arbitrum_modules_sim_*);
//! • alphix_v4 — USDC/USDT Arbitrum через V4 Quoter и Universal Router.
//!
//! Модуль и исполнитель ещё не развёрнуты — их код подставляет узел теста (ladder_path/overlay.rs). DEX заведена под своим
//! id, как вручную: строки справочника помечены «требует проверки узлом» и не подключаются (pools/kind_chain.rs).
//! Кто вызывает: cargo test; запись — ladder-record.yml (ARB_LADDER_RECORD).
//! От чего зависит: tests/ladder_path, tests/data/{ladder_path, arbitrum_modules_sim_*}. Моков нет.

mod ladder_path;

use alloy_primitives::{Address, address};
use arb::core::types::{PoolRef, PoolState, Side};
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::families::Family;
use arb::venues::bsc_dex::pools::load;
use arb::venues::bsc_dex::quote::select;
use ladder_path::overlay::{MODULE, contracts};
use ladder_path::path::launch;
use ladder_path::scene::{Net, Scene, row};
use ladder_path::{Overlay, node};
use serde_json::{Value, json};

const WETH: Address = address!("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1");
const USDT: Address = address!("0xFd086bC7CD5C481DCC9C85ebE478A1C0b69FCbb9");
const USDC: Address = address!("0xaf88d065e77c8cC2239327C5EDb3A432268e5831");
/// Блок живого Swap пары BrownFi V3 WETH/USDT (tests/data/arbitrum_modules_sim_2026-12-23_533860931).
const FRESH: u64 = 533_860_931;
const FRESH_SIM: &str = "arbitrum_modules_sim_2026-12-23_533860931";
/// Блок, где квотер Alphix отвечает в обе стороны до 5 USD (на блоках 536016617 и 536017609 он откатывал любые суммы).
const ALPHIX: u64 = 536_026_612;
const NOTE: &str = "публичный узел, только чтение; решение 585 ч. 4";

fn arbitrum(cash: Address, cash_ticker: &'static str) -> Net {
    Net {
        place: Place { id: "arb_dex", all: &["bsc_dex", "arb_dex"] },
        chain: "arbitrum",
        chain_id: 42161,
        gas_mode: "eip1559_l1",
        block_ms: 250,
        cash,
        cash_ticker,
        wrapped: WETH,
    }
}

/// Пул по ссылке — как его отдаёт проверка пары (pools/verify_woo.rs found).
fn found(family: &'static Family, reference: PoolRef, coin: Address, counter: Address) -> Found {
    let (token0, token1) = (coin.min(counter), coin.max(counter));
    Found { family, reference, token0, token1, coin, fee_pips: None, tick_spacing: None, bin_step: None, key: None, hooks: None }
}

/// Настройки модуля шага и лесенки сверх строки справочника.
fn module(hash: &str, code: impl std::fmt::Display, ladder: [&str; 3]) -> Vec<(&'static str, Value)> {
    vec![
        ("dex.factory_runtime_hash", json!(hash)),
        ("dex.router", json!(MODULE)),
        ("dex.module_runtime_hashes", json!([code.to_string()])),
        ("dex.pmm_ladder_usd", json!(ladder)),
        ("dex.pmm_ladder_counter", json!(true)),
        ("dex.oracle_fresh_margin_s", json!(10)),
    ]
}

/// Сцена BrownFi: сеть, запись `name` на блоке FRESH, пул курса WETH к расчётной монете.
async fn brownfi(name: &str, net: Net, overlay: Overlay, pool: &str) -> Scene {
    let cash = net.cash;
    let s = Scene::new(net, node::start(name, Some(FRESH), overlay).await).await;
    s.v3("uniswap_v3_arbitrum", pool, (WETH, cash), 500, 10).await;
    s
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/brownfi-v3.json.gz"]
async fn brownfi_v3_reaches_the_deal() {
    let (overlay, code) = contracts(FRESH_SIM, "BrownFiModule", WETH);
    let s = brownfi("brownfi-v3", arbitrum(USDT, "USDT"), overlay, "0x641C00A822e8b671738d32a431a4Fb6074E5c79d").await;
    let mut more = module("0x2d89d416b518ad186a506202e8998f516628b80230f8e165dee7ad7c4de45d32", code, ["1", "2", "5"]);
    more.push(("dex.oracle_amm_search_steps", json!(28)));
    let f = s.custom("brownfi_v3_module", &row("arbitrum", "brownfi-v3")["settings"], &more).await;
    let pair = PoolRef::Contract(address!("0x06a32f34fae5068040b8dcd6af41055196f93892"));
    let e = s.put(&found(f, pair, WETH, USDT), "WETH", USDT).await;
    println!("brownfi_v3: газ {:?}", s.walk(&e).await);
    s.node.finish(NOTE);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/brownfi-v2.json.gz"]
async fn brownfi_v2_dead_price_is_not_traded() {
    let (overlay, code) = contracts(FRESH_SIM, "BrownFiModule", WETH);
    let s = brownfi("brownfi-v2", arbitrum(USDC, "USDC"), overlay, "0xC6962004f452bE9203591991D15f6b388e09E8D0").await;
    let mut more = module("0x6ef5e56693c58ed9738831ce79495fbc52a28f96393f9d9fea8510e5b776bb92", code, ["1", "2", "5"]);
    more.push(("dex.oracle_amm_search_steps", json!(28)));
    let f = s.custom("brownfi_v2_module", &row("arbitrum", "brownfi-v2")["settings"], &more).await;
    let pair = PoolRef::Contract(address!("0x9106eef158990574f13ff631b730d5bf16d99139"));
    let e = s.put(&found(f, pair, WETH, USDC), "WETH", USDC).await;
    let PoolState::OraclePmm(d) = &e.pool.state else { panic!("состояние — не лесенка") };
    let stale = d.stale.as_ref().expect("цена должна быть устаревшей");
    println!("brownfi_v2: {stale:?}");
    assert!(stale.margin_s < 0 && !d.feasible && d.ladder_quote_in.is_empty() && d.ladder_base_in.is_empty());
    let dec = s.parts.tokens.decimals(&s.parts.ctx, USDC).await.unwrap();
    for side in [Side::Buy, Side::Sell] {
        let Err(why) = select::usable(&s.parts.quoting(), &e, side, dec) else { panic!("допуск {side:?} при мёртвой цене") };
        println!("brownfi_v2 {side:?}: {why}");
    }
    s.node.finish(NOTE);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/brownfi-nofeed.json.gz"]
async fn brownfi_missing_feed_is_told_once() {
    let (overlay, code) = contracts(FRESH_SIM, "BrownFiModule", WETH);
    let s = brownfi("brownfi-nofeed", arbitrum(USDC, "USDC"), overlay, "0xC6962004f452bE9203591991D15f6b388e09E8D0").await;
    let mut more = module("0x2d89d416b518ad186a506202e8998f516628b80230f8e165dee7ad7c4de45d32", code, ["1", "2", "5"]);
    more.push(("dex.oracle_amm_search_steps", json!(28)));
    let f = s.custom("brownfi_v3_module", &row("arbitrum", "brownfi-v3")["settings"], &more).await;
    let pair = PoolRef::Contract(address!("0x6a06834df5bd2321bf892a1fbcb964467d3c17d7"));
    let wbtc = address!("0x2f2a2543B76A4166549F7aaB2e75Bef0aefC5B0f");
    let pool = found(f, pair, wbtc, USDC);
    let e = s.put(&pool, "WBTC", USDC).await;
    let dec = s.parts.tokens.decimals(&s.parts.ctx, USDC).await.unwrap();
    let Err(why) = select::usable(&s.parts.quoting(), &e, Side::Buy, dec) else { panic!("допуск без ленты цены") };
    println!("brownfi без ленты: {why}");
    assert!(why.contains("лента цены не заведена у оракула"), "{why}");
    let (p, before) = (&s.parts, s.node.seen());
    load::entry(&p.ctx, &p.tokens, &p.registry, &pool, "WBTC", USDC, FRESH + 1).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(s.node.seen(), before, "следующий блок: узел спрошен снова");
    s.node.finish(NOTE);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/nabla.json.gz"]
async fn nabla_reaches_the_deal() {
    let weth = address!("0x4200000000000000000000000000000000000006");
    let usdc = address!("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
    let btc = address!("0xcbB7C0000aB88B473b1f5aFd9ef808440eed33Bf");
    let router = address!("0x791Fee7b66ABeF59630943194aF17B029c6F487B");
    let net = Net {
        place: Place { id: "base_dex", all: &["bsc_dex", "base_dex"] },
        chain: "base",
        chain_id: 8453,
        gas_mode: "op_stack_eip1559",
        block_ms: 2000,
        cash: usdc,
        cash_ticker: "USDC",
        wrapped: weth,
    };
    let (overlay, code) = contracts("arbitrum_modules_sim_2026-12-23_base", "NablaModule", weth);
    let s = Scene::new(net, node::start("nabla", None, overlay).await).await;
    s.v3("uniswap-v3-base", "0xd0b53D9277642d899DF5C87A3966A349A798F224", (weth, usdc), 500, 10).await;
    s.v3("uniswap-v3-base", "0x10648ba41b8565907cfa1496765fa4d95390aa0d", (address!("0x2Ae3F1Ec7F1F5012CFEab0185bfc7aa3cf0DEc22"), weth), 500, 10).await;
    // Адреса Base — docs.nabla.fi; адаптер цен — Router.oracleAdapter() на цепи. Покрытие пула — около 4 USD (23.12.2026).
    let mut more = module("0x8b07121244c78224dbed8cada0a3584a00dec391f1d7de70e2b4e2f8eb6415c8", code, ["1", "2", "3"]);
    more.extend([
        ("dex.factory", json!("0xd24d145f5E351de52934A7E1f8cF55b907E67fFF")),
        ("dex.pmm_pool", json!(router)),
        ("dex.oracle", json!("0x67fd9a4a1ae2362616757f0c616fd103c55d1d25")),
    ]);
    let f = s.custom("nabla_module", &row("arbitrum", "nabla")["settings"], &more).await;
    let pair = PoolRef::Multi { contract: router, token0: btc.min(weth), token1: btc.max(weth) };
    let e = s.put(&found(f, pair, btc, weth), "cbBTC", weth).await;
    println!("nabla: газ {:?}", s.walk(&e).await);
    s.node.finish(NOTE);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "нет записи: ladder-record.yml — tests/data/ladder_path/alphix.json.gz"]
async fn alphix_reaches_the_deal() {
    const HOOK: &str = "5e645c3d580976ca9e3fe77525d954e73a0ce0c0";
    let s = Scene::new(arbitrum(USDT, "USDT"), node::start("alphix", Some(ALPHIX), Overlay::new()).await).await;
    s.v3("uniswap_v3_arbitrum", "0x641C00A822e8b671738d32a431a4Fb6074E5c79d", (WETH, USDT), 500, 10).await;
    // getPoolKey() крючка: USDC, USDT, динамическая комиссия, шаг 1, крючок.
    let word = |x: &str| format!("{x:0>64}");
    let (a, b) = (format!("{USDC:x}"), format!("{USDT:x}"));
    let key = format!("0x{}", [a.as_str(), b.as_str(), "800000", "1", HOOK].map(word).concat());
    let role = format!("hook@0x{HOOK}@0xe01db1c860361e235b9c24981e2f2ff6d26fa5ec9a1d27e7e2529c00d14c80a0");
    let more = [
        ("dex.launch_roles", json!([role])),
        ("dex.launch_pool_keys", json!([key])),
        ("dex.pmm_ladder_usd", json!(["1", "2", "5"])),
    ];
    let cfg = row("arbitrum", "alphix")["settings"].clone();
    let family = s.custom("alphix_v4", &cfg, &more).await;
    let mut f = launch(family, cfg["dex.pool_manager"].as_str().unwrap().parse().unwrap(), &key);
    f.coin = USDC;
    let e = s.put(&f, "USDC", USDT).await;
    println!("alphix: газ {:?}", s.walk(&e).await);
    s.node.finish(NOTE);
}
