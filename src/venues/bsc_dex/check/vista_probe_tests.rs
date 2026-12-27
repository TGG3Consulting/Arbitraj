//! Файл: venues/bsc_dex/check/vista_probe_tests.rs
//! Что проверяет: решение 707. Н4 — у EtherVista с размещённым модулем и исполнителем проба идёт шагом модуля, а не официальным
//! роутером; запас меньше сбора — отказ с причиной, а не откат. Н6 — vista_pricing::wire называет эту причину, покупке запас не
//! нужен. Н2 — «Показать» и «Забрать» (ethervista_reserve::own) работают, когда фабрика EtherVista уже назвала другой роутер, а вид
//! вернули к прежнему; «Внести» (state) — отказ. Узел — replay_node.rs: на вопросы сцены — её ответы, на прочие — ошибка.
//! Код модуля — tests/data/eth_modules_2026-12-27.json; адреса пары и сборы условные.
//! Кто вызывает: cargo test (check/vista_probe.rs, mod tests).

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use serde_json::{Value, json};

use super::super::super::exec::vista_wire::Form;
use super::super::super::pools::registry::Entry;
use super::super::super::pools::{ethervista::VistaMarket, ethervista_known::SHORT, ethervista_reserve, families, verify};
use super::super::super::quote::vista_pricing;
use super::super::super::replay_node::{self, Node};
use super::Probe;
use crate::core::types::{EtherVistaState, Pool, PoolRef, PoolState, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::settings::accounts::ROW_PROBE;
use crate::settings::scope::Scope;

alloy::sol! {
    interface IScene {
        function router() external view returns(address);
        function factory() external view returns(address);
        function WETH() external view returns(address);
        function weth() external view returns(address);
        function owner() external view returns(address);
        function feeReserve() external view returns(uint256);
        function INIT_CODE_HASH() external view returns(bytes32);
        function getPair(address tokenA,address tokenB) external view returns(address);
        function getReserves() external view returns(uint112 r0,uint112 r1,uint32 ts);
        function balanceOf(address account) external view returns(uint256);
        function buyTotalFee() external view returns(uint8);
        function sellTotalFee() external view returns(uint8);
        function usdcToEth(uint256 units) external view returns(uint256);
    }
}

const ID: &str = "ethervista";
const FACTORY: Address = Address::repeat_byte(0xfa);
const ROUTER: Address = Address::repeat_byte(0x20);
const MODULE: Address = Address::repeat_byte(0xad);
const WALLET: Address = Address::repeat_byte(0x91);
const TOKEN: Address = Address::repeat_byte(0x11);
const WETH: Address = Address::repeat_byte(0xc0);
const INIT: B256 = B256::repeat_byte(0x77);
/// Сбор за продажу и за покупку, wei.
const FEE: u64 = 13_000_000_000_000_000;

fn module_code() -> Bytes {
    let rec: Value = serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/eth_modules_2026-12-27.json"))).unwrap();
    let d = rec["deploys"].as_array().unwrap().iter().find(|d| d["kind"] == "ethervista_v5").unwrap();
    d["code"].as_str().unwrap().parse().unwrap()
}

/// Узел сцены: на модуле `reserve` wei, действующий роутер фабрики — `active`; вид DEX — `kind`.
async fn scene(tag: &str, kind: &str, active: Address, reserve: u64) -> Node {
    let block = keccak256(tag); // свой блок сцены: сверка роутера помнится по блоку (ethervista_registry.rs)
    let at = json!({"blockHash": block, "requireCanonical": true});
    let pool = verify::v2_create2(FACTORY, TOKEN, WETH, INIT);
    let head = json!({"hash": block, "number": "0x64", "timestamp": "0x64"});
    let mut rows = vec![
        json!({"method": "eth_getBlockByNumber", "params": ["latest", false], "result": head}),
        json!({"method": "eth_getBlockByNumber", "params": ["0x64", false], "result": head}),
        json!({"method": "eth_getBalance", "params": [MODULE, at], "result": U256::from(reserve)}),
    ];
    for (a, code) in [(FACTORY, Bytes::from_static(&[1])), (ROUTER, Bytes::from_static(&[2])), (MODULE, module_code())] {
        rows.push(json!({"method": "eth_getCode", "params": [a, at], "result": code}));
    }
    let word = |a: Address| Bytes::from(a.into_word().to_vec());
    let number = |v: u64| Bytes::from(U256::from(v).to_be_bytes_vec());
    let mut call = |to: Address, data: Vec<u8>, result: Bytes| {
        rows.push(json!({"method": "eth_call", "params": [{"to": to, "data": Bytes::from(data)}, at], "result": result}));
    };
    call(FACTORY, IScene::routerCall {}.abi_encode(), word(active));
    call(FACTORY, IScene::INIT_CODE_HASHCall {}.abi_encode(), Bytes::from(INIT.to_vec()));
    call(FACTORY, IScene::getPairCall { tokenA: TOKEN, tokenB: WETH }.abi_encode(), word(pool));
    call(ROUTER, IScene::factoryCall {}.abi_encode(), word(FACTORY));
    call(ROUTER, IScene::WETHCall {}.abi_encode(), word(WETH));
    call(WETH, IScene::balanceOfCall { account: ROUTER }.abi_encode(), number(0));
    call(pool, IScene::factoryCall {}.abi_encode(), word(FACTORY));
    let reserves = [U256::from(1_000_000_u64), U256::from(2_000_000_u64), U256::from(1_u64)];
    call(pool, IScene::getReservesCall {}.abi_encode(), Bytes::from(reserves.iter().flat_map(|v| v.to_be_bytes_vec()).collect::<Vec<u8>>()));
    call(pool, IScene::buyTotalFeeCall {}.abi_encode(), number(7));
    call(pool, IScene::sellTotalFeeCall {}.abi_encode(), number(7));
    call(TOKEN, IScene::balanceOfCall { account: pool }.abi_encode(), number(1_000_000));
    call(WETH, IScene::balanceOfCall { account: pool }.abi_encode(), number(2_000_000));
    call(ROUTER, IScene::usdcToEthCall { units: U256::from(7) }.abi_encode(), number(FEE));
    call(MODULE, IScene::factoryCall {}.abi_encode(), word(FACTORY));
    call(MODULE, IScene::routerCall {}.abi_encode(), word(ROUTER));
    call(MODULE, IScene::wethCall {}.abi_encode(), word(WETH));
    call(MODULE, IScene::ownerCall {}.abi_encode(), word(WALLET));
    call(MODULE, IScene::feeReserveCall {}.abi_encode(), number(reserve));
    let mut node = replay_node::start(tag, (1, "eth_dex", "ethereum"), rows, &[]).await;
    node.parts.ctx.account = None;
    node.set("dex.default_chain", Scope::Global, json!("ethereum")).await;
    node.set("dex.native_wrapped", Scope::Venue("eth_dex".into()), json!(WETH)).await;
    let hash = |b: &[u8]| json!(keccak256(b));
    for (name, v) in [
        ("dex.kind", json!(kind)),
        ("dex.factory", json!(FACTORY)),
        ("dex.quoter", json!(ROUTER)),
        ("dex.router", json!(MODULE)),
        ("dex.factory_runtime_hash", hash(&[1])),
        ("dex.router_runtime_hash", hash(&[2])),
        ("dex.pool_code_hashes", json!([INIT])),
        ("dex.module_runtime_hashes", json!([keccak256(module_code())])),
    ] {
        node.set(name, Scope::Dex(ID.into()), v).await;
    }
    let a = node.parts.ctx.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "тест", "wallet.test.key", "eth_dex", "тест").await.unwrap();
    a.set_executor(&id, Some("0x00000000000000000000000000000000000000ee".into()), "тест").await.unwrap();
    a.map_set(ROW_PROBE, Some(&id), "тест").await.unwrap();
    node
}

fn entry(kind: &str) -> Entry {
    let f = families::make(ID, kind).unwrap();
    let state = EtherVistaState {
        reserve0: U256::from(1_000_000_u64),
        reserve1: U256::from(2_000_000_u64),
        balance0: U256::from(1_000_000_u64),
        balance1: U256::from(2_000_000_u64),
        wrapped: WETH,
        buy_fee: U256::from(FEE),
        sell_fee: U256::from(FEE),
    };
    Entry {
        family: f,
        pool: Pool {
            venue: VenueId("eth_dex".into()),
            family: f.id.into(),
            kind: f.kind,
            reference: PoolRef::Contract(verify::v2_create2(FACTORY, TOKEN, WETH, INIT)),
            token0: TOKEN,
            token1: WETH,
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            hooks: None,
            state: PoolState::EtherVista(Box::new(state)),
            block: 100,
            received_at: chrono::Utc::now(),
        },
        ticker: String::new(),
        coin: TOKEN,
        usdt: WETH,
        key: None,
        ticks: None,
        bins: None,
        synced_block: 100,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    }
}

#[tokio::test]
async fn placed_module_is_probed_itself_and_a_short_reserve_is_named() {
    let e = entry("ethervista_v5");
    let node = scene("vista-probe-full", "ethervista_v5", ROUTER, FEE).await;
    let got = Probe::of(&node.parts.ctx, &e, 100, WALLET).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert!(got.is_none(), "пробу ведёт шаг исполнителя, а не официальный роутер");
    let node = scene("vista-probe-short", "ethervista_v5", ROUTER, FEE - 1).await;
    let why = Probe::of(&node.parts.ctx, &e, 100, WALLET).await.err().expect("запаса не хватает");
    assert_eq!((why.code, why.message.contains(SHORT)), (ErrorCode::NoRoute, true), "{}", why.message);
}

#[tokio::test]
async fn owner_gets_the_reserve_back_after_the_router_changed() {
    let other = Address::repeat_byte(0x21);
    let node = scene("vista-own", "ethervista_native", other, FEE).await;
    let ctx = &node.parts.ctx;
    let got = ethervista_reserve::own(ctx, ID).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(got, (MODULE, WALLET, U256::from(FEE)));
    assert_eq!(ethervista_reserve::state(ctx, ID).await.err().map(|e| e.code), Some(ErrorCode::NotApplicable), "вносить некуда");
    // Чужой код по адресу модуля — отказ.
    node.set("dex.module_runtime_hashes", Scope::Dex(ID.into()), json!([B256::repeat_byte(5)])).await;
    assert_eq!(ethervista_reserve::own(ctx, ID).await.err().map(|e| e.code), Some(ErrorCode::InvalidAddress));
}

#[tokio::test]
async fn only_the_sale_needs_the_reserve() {
    let node = scene("vista-wire", "ethervista_v5", ROUTER, 0).await;
    let (ctx, e) = (&node.parts.ctx, entry("ethervista_v5"));
    let mut m = VistaMarket {
        reserve0: U256::from(1_000_000_u64),
        reserve1: U256::from(2_000_000_u64),
        balance0: U256::from(1_000_000_u64),
        balance1: U256::from(2_000_000_u64),
        wrapped: WETH,
        buy_fee: U256::from(FEE),
        sell_fee: U256::from(FEE),
        router_weth: U256::ZERO,
        native: ROUTER,
        adapter: Some(MODULE),
        reserve_owner: Some(WALLET),
        fee_reserve: U256::from(FEE - 1),
    };
    let target = |m: &VistaMarket, input: Address| vista_pricing::wire(ctx, &e, input, m, Form::ModuleToken).map(|w| w.0);
    assert_eq!(target(&m, WETH).unwrap(), MODULE);
    let why = target(&m, TOKEN).unwrap_err();
    assert_eq!((why.code, why.message.contains(SHORT)), (ErrorCode::NoRoute, true), "{}", why.message);
    m.fee_reserve = U256::from(FEE);
    assert_eq!(target(&m, TOKEN).unwrap(), MODULE);
}
