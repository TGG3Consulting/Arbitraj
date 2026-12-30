//! Файл: tests/ladder_path_books.rs
//! Что делает: решение 585 ч. 4 (группа 1) — сквозной путь книг ончейн на записи публичного узла: загрузка → сверка с
//! квотером → проба налога и газа через исполнитель и модуль шага → допуск стороны к котировке и сделке:
//! • clober_v1_module — USDC/USDT (фабрика v1.1.0) и WETH/USDC.e (фабрика v1.0.0);
//! • mangrove_module — WETH/USDC; lighter_v1_module — книга 0 WETH/USDC.e.
//!
//! Книги наполнены заявками условного мейкера — пролог узла теста (ladder_path/prologue.rs): те же вызовы, что в записи
//! сцен tests/data/arbitrum_books_scene_* (tools/arbitrum_record/books_scene.py), на блоке записи. Модуль и исполнитель ещё
//! не развёрнуты — их код подставляет узел теста (ladder_path/overlay.rs). DEX заведена под своим id, как вручную: в
//! справочнике виды выключены, строка Lighter помечена и не подключается (pools/kind_chain.rs).
//! Цена вышла из окна чтения перед ордером — clober_price_left_the_window_is_refused_before_the_order.
//! Кто вызывает: cargo test; запись — ladder-record.yml (ARB_LADDER_RECORD, строки record_books.txt).
//! От чего зависит: tests/ladder_path, tests/data/{ladder_path, arbitrum_books_scene_2026-12-23}. Моков нет.

mod ladder_path;

use alloy_primitives::{Address, B256, U256, address, keccak256};
use arb::core::types::{Asset, DexRoute, PoolRef, Quote, RouteHop, RouteLeg, RouteMode, Side, TokenTaxes};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Place;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{admit::Members, settle_close};
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::verify::{self, Verdict};
use arb::venues::bsc_dex::quote::via::Via;
use ladder_path::node;
use ladder_path::overlay::{MODULE, placed};
use ladder_path::prologue::Prologue;
use ladder_path::scene::{Net, Scene, row};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const WETH: Address = address!("0x82aF49447D8a07e3bd95BD0d56f35241523fBab1");
const USDC: Address = address!("0xaf88d065e77c8cC2239327C5EDb3A432268e5831");
const USDCE: Address = address!("0xFF970A61A04b1cA14834A43f5dE4533eBDDB5CC8");
const USDT: Address = address!("0xFd086bC7CD5C481DCC9C85ebE478A1C0b69FCbb9");
/// Пулы курса Uniswap V3 0,05 %: WETH к USDC, USDC.e и USDT.
const RATE_USDC: &str = "0xC6962004f452bE9203591991D15f6b388e09E8D0";
const RATE_USDCE: &str = "0xC31E54c7a869B9FcBEcc14363CF510d1c41fa443";
const RATE_USDT: &str = "0x641C00A822e8b671738d32a431a4Fb6074E5c79d";

const NOTE: &str = "публичный узел, только чтение; заявки мейкера — пролог; решение 585 ч. 4";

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
    Prologue { calls, state, seen_by, later: Vec::new() }
}

/// Сцена книги `name`: запись узла `file`, id DEX и строка справочника `(kind, id)`, пара `(монета, расчётная)`, пул курса
/// WETH, dex.load_batch, вызовы мейкера после закреплённого блока. Возвращает: сцену, найденный пул и его запись.
async fn open(
    (name, file): (&str, &str),
    (kind, id): (&str, &str),
    (coin, cash): (Address, Address),
    rate: &str,
    (batch, later): (u64, fn(&Value) -> Vec<Value>),
) -> (Scene, Found, Entry) {
    let rec = recorded(name);
    let case = &rec["cases"][0];
    let module = case["names"].as_array().unwrap().iter().position(|n| n == "module").unwrap();
    let (overlay, code) = placed(case["node1"][module]["data"].as_str().unwrap().to_string(), WETH);
    let node = node::start_after(file, None, overlay, Prologue { later: later(&rec), ..makers(&rec) }).await;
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
    s.parts.ctx.settings.set("dex.load_batch", place, Some(json!(batch)), "тест").await.unwrap_or_else(|e| panic!("{e:?}"));
    s.v3("uniswap_v3_arbitrum", rate, (WETH, cash), 500, 10).await;
    let set = [("dex.router", json!(MODULE)), ("dex.module_runtime_hashes", json!([code.to_string()]))];
    let family = s.custom(kind, &row("arbitrum", id)["settings"], &set).await;
    let (token0, token1) = (coin.min(cash), coin.max(cash));
    let contract = rec["market"].as_str().unwrap().parse().unwrap();
    let reference = PoolRef::Multi { contract, token0, token1 };
    let f = Found { family, reference, token0, token1, coin, fee_pips: None, tick_spacing: None, bin_step: None, key: None, hooks: None };
    let e = s.put(&f, if coin == WETH { "WETH" } else { "USDC" }, cash).await;
    (s, f, e)
}

/// Весь путь книги сцены `name` (см. open). Паника — шаг не пройден.
async fn walk(name: &str, dex: (&str, &str), pair: (Address, Address), rate: &str) {
    let file = format!("book-{name}");
    let (s, _, e) = open((name, &file), dex, pair, rate, (16, |_| Vec::new())).await;
    println!("{name}: газ {:?}", s.walk(&e).await);
    s.node.finish(NOTE);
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

/// Сдвиг цены: заявка на покупку до второй цены продажи берёт две лучшие заявки (исполняется сразу, postOnly = нет) —
/// лучшая продажа 10000 → 10009, лучшая покупка 9998 → 10002. Слова структуры ордера: 4 — индекс, 5 — raw, 6 — postOnly.
fn price_up(s: &Value) -> Vec<Value> {
    let mut bid = s["maker"].as_array().unwrap().last().unwrap().clone();
    let second = s["levels"].as_array().unwrap().iter().filter(|l| l[0] == 0).nth(1).unwrap()[1].as_u64().unwrap();
    let mut data = bid["input"].as_str().unwrap().to_string();
    for (i, v) in [(4, second), (5, 500_000_000), (6, 0)] {
        data.replace_range(10 + 64 * i..74 + 64 * i, &format!("{v:064x}"));
    }
    bid["input"] = json!(data);
    bid["from"] = s["maker_from"].clone();
    vec![bid]
}

/// Суд 23.12.2026: цена вышла из окна прошлого чтения — предторговая верификация отказывает с причиной без второго шага
/// чтения, пул ждёт внеочередного фонового чтения (недостоверен), после него верификация того же плана проходит.
#[tokio::test(flavor = "multi_thread")]
async fn clober_price_left_the_window_is_refused_before_the_order() {
    let dex = ("clober_window", "clober-v1");
    let (s, f, e) = open(("clober_v11", "book-clober_window"), dex, (USDC, USDT), RATE_USDT, (8, price_up)).await;
    s.walk(&e).await;
    let (p, r) = (&s.parts, &e.pool.reference);
    for (k, v) in [("verify.max_staleness_blocks", json!(1)), ("verify.max_price_drift_pct", json!("5")), ("verify.timeout_ms", json!(600_000)), ("exec.dex_slippage_pct", json!("1"))] {
        p.ctx.settings.set(k, Scope::Venue("arb_dex".into()), Some(v), "тест").await.unwrap_or_else(|e| panic!("{k}: {e:?}"));
    }
    let q = p.quoting();
    let taxes = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    let v = Via { q: &q, coin: USDC, usdt: USDT, side: Side::Buy, taxes: &taxes, coin_dec: 6, usdt_dec: 6 };
    let names = Names { usdt: (USDT, "USDT"), coin: (USDC, "USDC"), mids: &q.mids, gas: "ETH" };
    let hop = RouteHop { family: e.family.id.into(), kind: e.pool.kind, pool: r.clone(), fee_mode: None };
    let leg = RouteLeg { share: Decimal::ONE, hops: vec![hop], expected_out: Decimal::TEN };
    let route = DexRoute { mode: RouteMode::Graph, legs: vec![leg], block: s.node.block, gas_units: 0, executable: true, exec_note: None };
    let plan = Quote {
        venue: p.ctx.venue(),
        asset: Asset { chain: None, ticker: "USDC".into(), contract: Some(USDC) },
        side: Side::Buy,
        qty: Decimal::TEN,
        fillable_qty: Decimal::TEN,
        avg_price: Decimal::ONE,
        costs: Vec::new(),
        route: Some(route),
        signal_route: None,
        pick: None,
        at: chrono::Utc::now(),
        cash: arb::core::types::Cash::Base,
        raw: None,
    };
    let verdict = async || verify::run(&v, &names, &plan, U256::from(100_000_000u64), Decimal::TWO).await.unwrap_or_else(|e| panic!("{e:?}"));

    p.heads.observe(s.node.block + 1);
    let before = s.node.seen();
    let Verdict::Reject { reason, .. } = verdict().await else { panic!("цена вне окна, а верификация прошла") };
    println!("отказ: {reason}; новых вызовов {}", s.node.seen() - before);
    assert!(reason.contains("цена вышла из прочитанного окна"), "{reason}");
    // Один шаг: две полные стороны, две лучшие цены и окно 8 индексов на сторону (глубина и цена) — второго окна нет.
    assert!(s.node.seen() - before <= 4 + 2 * 2 * 8, "второй шаг чтения перед ордером");
    assert!(p.registry.holds().rereading(r) && !p.registry.get(r).unwrap().valid, "пул не ждёт фонового чтения");
    p.heads.observe(s.node.block + 2);
    let mut m = Members { pools: vec![(f, "USDC".into())], deep: vec![true], missing: Vec::new(), abandoned: Vec::new(), loaded: true };
    assert!(settle_close::on_head(&s.pools, &mut m, s.node.block + 2, |_, _| false).await.is_ok());
    assert!(m.missing.is_empty() && p.registry.get(r).unwrap().valid, "фоновое чтение не вернуло пул");
    if let Verdict::Reject { reason, .. } = verdict().await {
        panic!("после фонового чтения: {reason}");
    }
    s.node.finish(NOTE);
}
