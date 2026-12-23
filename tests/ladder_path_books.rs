//! Файл: tests/ladder_path_books.rs
//! Что делает: решение 585 ч. 4 (группа 1) — сквозной путь книг ончейн на записи публичного узла: загрузка → сверка с
//! квотером → проба налога и газа через исполнитель и модуль шага → допуск стороны к котировке и сделке:
//! • clober_v1_module — USDC/USDT (фабрика v1.1.0) и WETH/USDC.e (фабрика v1.0.0);
//! • mangrove_module — WETH/USDC; lighter_v1_module — книга 0 WETH/USDC.e.
//!
//! Книги наполнены заявками условного мейкера — пролог узла теста (ladder_path/prologue.rs): те же вызовы, что в записи
//! сцен tests/data/arbitrum_books_scene_* (tools/arbitrum_record/books_scene.py), на блоке сцены. Модуль и исполнитель ещё
//! не развёрнуты — их код подставляет узел теста (ladder_path/overlay.rs). DEX заведена под своим id, как вручную: в
//! справочнике виды выключены, строка Lighter помечена и не подключается (pools/kind_chain.rs).
//! Кто вызывает: cargo test; запись — ladder-record.yml (ARB_LADDER_RECORD, строки record_books.txt).
//! От чего зависит: tests/ladder_path, tests/data/{ladder_path, arbitrum_books_scene_2026-12-23}. Моков нет.

mod ladder_path;

use alloy_primitives::{Address, B256, U256, address, keccak256};
use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::pools::discover::Found;
use ladder_path::node;
use ladder_path::overlay::{MODULE, deployed};
use ladder_path::prologue::Prologue;
use ladder_path::scene::{Net, Scene, row};
use serde_json::{Value, json};

const WETH: Address = address!("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1");
const USDC: Address = address!("0xaf88d065e77c8cC2239327C5EDb3A432268e5831");
const USDCE: Address = address!("0xFF970A61A04b1cA14834A43f5dE4533eBDDB5CC8");
const USDT: Address = address!("0xFd086bC7CD5C481DCC9C85ebE478A1C0b69FCbb9");
/// Пулы курса Uniswap V3 0,05 %: WETH к USDC, USDC.e и USDT.
const RATE_USDC: &str = "0xC6962004f452bE9203591991D15f6b388e09E8D0";
const RATE_USDCE: &str = "0xC31E54c7a869B9FcBEcc14363CF510d1c41fa443";
const RATE_USDT: &str = "0x641C00A822e8b671738d32a431a4Fb6074E5c79d";

/// Сцена `name` записи books_scene.py. Паника — такой нет.
fn recorded(name: &str) -> Value {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/arbitrum_books_scene_2026-12-23/scene.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(file).expect(file)).unwrap();
    doc["scenes"].as_array().unwrap().iter().find(|s| s["name"] == name).expect(name).clone()
}

/// Заявки мейкера сцены: его вызовы, монеты и натив — подменой слотов (как books_scene.py payload).
fn makers(s: &Value) -> Prologue {
    let maker = s["maker_from"].as_str().unwrap();
    let who: Address = maker.parse().unwrap();
    let rich = format!("{:#x}", B256::from(U256::from(1u8) << 100usize));
    let mut state = vec![(maker.to_string(), json!({"balance": format!("{:#x}", U256::from(10u8).pow(U256::from(21u8)))}))];
    for (token, slot) in s["slots"].as_object().unwrap() {
        let at = B256::from(U256::from(slot.as_u64().unwrap()));
        let key = keccak256([who.into_word().0, at.0].concat());
        state.push((token.to_lowercase(), json!({"stateDiff": {format!("{key:#x}"): rich}})));
    }
    let mut calls = s["maker"].as_array().unwrap().clone();
    calls.iter_mut().for_each(|c| c["from"] = json!(maker));
    let mut seen_by = vec![s["market"].as_str().unwrap().to_lowercase()];
    seen_by.extend(s["reads"].as_array().unwrap().iter().map(|r| r[0].as_str().unwrap().to_lowercase()));
    Prologue { calls, state, seen_by }
}

/// Весь путь книги сцены `name`: вид и строка справочника `(kind, id)`, пара `(монета, расчётная)`, пул курса WETH.
/// Паника — шаг не пройден.
async fn walk(name: &str, (kind, id): (&str, &str), (coin, cash): (Address, Address), rate: &str) {
    let rec = recorded(name);
    let case = &rec["cases"][0];
    let module = case["names"].as_array().unwrap().iter().position(|n| n == "module").unwrap();
    let (overlay, code) = deployed(case["node1"][module]["data"].as_str().unwrap().to_string(), WETH);
    let node = node::start_after(&format!("book-{name}"), case["block"].as_u64(), overlay, makers(&rec)).await;
    let net = Net {
        place: Place { id: "arb_dex", all: &["bsc_dex", "arb_dex"] },
        chain: "arbitrum",
        chain_id: 42161,
        gas_mode: "eip1559_l1",
        block_ms: 250,
        cash,
        // USDC.e — та же расчётная монета сцены под своим адресом.
        cash_ticker: if cash == USDT { "USDT" } else { "USDC" },
        wrapped: WETH,
    };
    let s = Scene::new(net, node).await;
    let place = Scope::Venue(s.net.place.id.into());
    s.parts.ctx.settings.set("dex.load_batch", place, Some(json!(16)), "тест").await.unwrap_or_else(|e| panic!("{e:?}"));
    s.v3("uniswap_v3_arbitrum", rate, (WETH, cash), 500, 10).await;
    let set = [("dex.router", json!(MODULE)), ("dex.module_runtime_hashes", json!([code.to_string()]))];
    let family = s.custom(kind, &row("arbitrum", id)["settings"], &set).await;
    let (token0, token1) = (coin.min(cash), coin.max(cash));
    let contract = rec["market"].as_str().unwrap().parse().unwrap();
    let reference = PoolRef::Multi { contract, token0, token1 };
    let f = Found { family, reference, token0, token1, coin, fee_pips: None, tick_spacing: None, bin_step: None, key: None, hooks: None };
    let e = s.put(&f, if coin == WETH { "WETH" } else { "USDC" }, cash).await;
    println!("{name}: газ {:?}", s.walk(&e).await);
    s.node.finish("публичный узел, только чтение; заявки мейкера — пролог; решение 585 ч. 4");
}

#[tokio::test(flavor = "multi_thread")]
async fn clober_v11_reaches_the_deal() {
    walk("clober_v11", ("clober_v1_module", "clober-v1"), (USDC, USDT), RATE_USDT).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clober_v10_reaches_the_deal() {
    walk("clober_v10", ("clober_v1_module", "clober-v1-0"), (WETH, USDCE), RATE_USDCE).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mangrove_reaches_the_deal() {
    walk("mangrove", ("mangrove_module", "mangrove"), (WETH, USDC), RATE_USDC).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lighter_reaches_the_deal() {
    walk("lighter", ("lighter_v1_module", "lighter-v1"), (WETH, USDCE), RATE_USDCE).await;
}
