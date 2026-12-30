//! Файл: tests/multicur_sell_for_common/mod.rs
//! Что делает: решение 770 — стенд продажи монеты за валюту возврата R (её роль играет BTCB): площадка на пулах записи route_common или на составленном пути
//! «монета — D — R», локальный узел и канал. Ответы узла составлены по документации методов, выход обмена и квотера — расчёт самого пула.
//! Кто вызывает: tests/multicur_sell_for_770.rs. От чего зависит: arb::venues::bsc_dex, tests/route_common, contracts/out/v2, axum. Моков бота нет.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::{Address, B256, U256, hex, keccak256};
use arb::core::types::{Asset, Cash, DexRoute, OwnPx, Pair, PoolRef, PoolState, Side, TradeRequest, TradeResult, VenueId};
use arb::gateway::contract::Venue;
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::storage::journal::Journal;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::swap_ctx::{self, SwapCtx};
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::core::types::TokenTaxes;
use arb::venues::bsc_dex::check::service_tax;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::registry::Entry;
use axum::{Json, Router, extract::State, routing::post};
use super::route_common::{self, BTCB, CAKE, CAKE_BTCB_UNI, USDT};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;

pub const HEAD: u64 = 24_000_000;
pub const QTY: u64 = 1000;
pub const VENUE: &str = "bsc_dex";

/// Адрес исполнителя кошелька и пулы составленного пути.
pub const EXECUTOR: Address = Address::repeat_byte(0xec);
const CAKE_NET: Address = Address::repeat_byte(0x5c);
const NET_R: Address = Address::repeat_byte(0x5a);

/// Чем продаётся монета за R.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    /// Свой пул «монета — R» записи.
    Own,
    /// Пул «монета — R» один и записан стороной R: обе — среди промежуточных.
    Turned,
    /// Прямого пула нет: «монета — D — R», оба пула одного роутера.
    Router,
    /// То же, пул «D — R» — у форка со своим роутером: бандл из двух обменов.
    Bundle,
    /// То же одной транзакцией через исполнитель кошелька.
    Executor,
}

/// Узел и канал отправки.
#[derive(Default)]
pub struct Node {
    /// Выход обмена всего объёма, единицы R.
    pub out: Mutex<U256>,
    pub wallet: Mutex<Address>,
    /// Пулы маршрута по порядку и монета выхода.
    pub way: Mutex<(Vec<Address>, Address)>,
    /// Подписанные транзакции, пришедшие в канал.
    pub sent: Mutex<Vec<Vec<u8>>>,
    /// Методы запросов.
    pub calls: Mutex<Vec<String>>,
    pub mined: AtomicBool,
    /// Резервы составленных пулов V2.
    reserves: Mutex<Vec<(Address, U256, U256)>>,
}

pub fn word(x: U256) -> String {
    format!("{x:064x}")
}

pub fn pad(a: Address) -> String {
    format!("0x{:0>64}", hex::encode(a))
}

impl Node {
    /// Перевод токена событием Transfer (EIP-20).
    fn moved(&self, token: Address, from: Address, to: Address, amount: U256, n: u64, hash: &Value) -> Value {
        json!({"address": token, "topics": ["0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef", pad(from), pad(to)], "data": format!("0x{}", word(amount)),
            "blockNumber": format!("{:#x}", HEAD + 1), "blockHash": B256::repeat_byte(1), "transactionHash": hash, "transactionIndex": "0x0",
            "logIndex": format!("{n:#x}"), "removed": false})
    }

    fn call(&self, to: &str, input: &str) -> String {
        // getReserves() составленного пула.
        if let Some(x) = self.reserves.lock().unwrap().iter().find(|x| to.eq_ignore_ascii_case(&x.0.to_string()) && input.starts_with("0x0902f1ac")) {
            return format!("0x{}{}{}", word(x.1), word(x.2), word(U256::from(1)));
        }
        let (many, one) = (U256::from(10).pow(U256::from(30)), U256::from(1));
        if input.starts_with("0xd06ca61f") {
            // getAmountsOut(сумма, путь): последний элемент — выход.
            let n = U256::from_str_radix(&input[10 + 128..10 + 192], 16).unwrap();
            let all = (0..n.to::<usize>()).map(|_| word(*self.out.lock().unwrap())).collect::<String>();
            return format!("0x{}{}{all}", word(U256::from(32)), word(n));
        }
        let words = match &input[..10] {
            // allowance(owner, spender) токена и allowance(user, token, spender) Permit2: (сумма, срок, номер).
            "0xdd62ed3e" => vec![many],
            "0x927da105" => vec![many, U256::from(1u64 << 40), one],
            // balanceOf(address).
            "0x70a08231" => vec![many],
            // Прочее — квотер: выход, цена после, пройденные тики, газ.
            _ => vec![*self.out.lock().unwrap(), one, one, one],
        };
        format!("0x{}", words.into_iter().map(word).collect::<String>())
    }

    /// Переводы транзакции `at` из `of`: одна — монета ушла, валюта выхода пришла; бандл — между ними D через кошелёк.
    fn logs(&self, (w, qty, paid): (Address, U256, Address), pools: &[Address], at: usize, of: usize, hash: &Value) -> Vec<Value> {
        let (last, mid) = (pools[pools.len() - 1], U256::from(10).pow(U256::from(21)));
        let mut all = vec![];
        if at == 0 {
            all.push(self.moved(CAKE, w, pools[0], qty, 0, hash));
        } else {
            all.push(self.moved(USDT, w, last, mid, 0, hash));
        }
        if at + 1 == of {
            all.push(self.moved(paid, last, w, *self.out.lock().unwrap(), 1, hash));
        } else {
            all.push(self.moved(USDT, pools[0], w, mid, 1, hash));
        }
        all
    }

    fn answer(&self, q: &Value) -> Value {
        let (p, method) = (&q["params"], q["method"].as_str().unwrap_or("?"));
        self.calls.lock().unwrap().push(method.into());
        let hash = |raw: &[u8]| json!(keccak256(raw));
        let mined = self.mined.load(Ordering::SeqCst);
        let sent = self.sent.lock().unwrap().clone();
        let result = match method {
            "eth_chainId" => json!("0x38"),
            "eth_blockNumber" => json!(format!("{HEAD:#x}")),
            "eth_gasPrice" => json!("0x5f5e100"),
            "eth_estimateGas" => json!("0x2b7e6"),
            "eth_getBalance" => json!("0x56bc75e2d63100000"),
            // Исполнитель — код версии v2 из репозитория, владелец (слот 0) — кошелёк, обёртка (слот 1).
            "eth_getCode" if p[0] == json!(EXECUTOR) => json!(format!("0x{}", include_str!("../../contracts/out/v2/ArbExecutor.bin-runtime").trim().trim_start_matches("0x"))),
            "eth_getStorageAt" => json!(pad(if p[1].as_str().unwrap().ends_with('1') { route_common::WBNB } else { *self.wallet.lock().unwrap() })),
            "eth_getCode" => json!("0x60"),
            "eth_getTransactionCount" => json!(format!("{:#x}", 7 + if mined { sent.len() } else { 0 })),
            "eth_getBlockByNumber" => json!({"number": p[0], "hash": B256::repeat_byte(1), "timestamp": format!("{:#x}", chrono::Utc::now().timestamp()),
                "baseFeePerGas": "0x0", "extraData": "0x", "transactions": []}),
            "eth_call" => json!(self.call(p[0]["to"].as_str().unwrap_or(""), p[0]["input"].as_str().or_else(|| p[0]["data"].as_str()).unwrap_or("0x00000000"))),
            // Проба плана: вызовы прошли, обмен последнего — событиями Swap пулов маршрута.
            "eth_simulateV1" => {
                let logs = |a: &Address| json!({"address": a, "topics": ["0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67"], "data": "0x"});
                let logs: Vec<Value> = self.way.lock().unwrap().0.iter().map(logs).collect();
                let back = |c: &Value| if c["input"].as_str().unwrap().starts_with("0x70a08231") { self.call("", "0x70a08231") } else { "0x".into() };
                let one = |c: &Value| json!({"status": "0x1", "returnData": back(c), "gasUsed": "0x2b7e6", "logs": logs});
                json!([{"calls": p[0]["blockStateCalls"][0]["calls"].as_array().unwrap().iter().map(one).collect::<Vec<_>>()}])
            }
            "eth_sendBundle" => {
                let all: Vec<Vec<u8>> = p[0]["txs"].as_array().unwrap().iter().map(|t| hex::decode(t.as_str().unwrap()).unwrap()).collect();
                let id = hash(&all.concat());
                self.sent.lock().unwrap().extend(all);
                id
            }
            "eth_sendRawTransaction" => {
                let raw = hex::decode(p[0].as_str().unwrap()).unwrap();
                self.sent.lock().unwrap().push(raw.clone());
                hash(&raw)
            }
            "eth_getTransactionReceipt" if mined && sent.iter().any(|raw| hash(raw) == p[0]) => {
                let (pools, paid) = self.way.lock().unwrap().clone();
                let (w, qty) = (*self.wallet.lock().unwrap(), U256::from(QTY) * U256::from(10).pow(U256::from(18)));
                json!({"transactionHash": p[0], "blockNumber": format!("{:#x}", HEAD + 1), "blockHash": B256::repeat_byte(1), "transactionIndex": "0x1", "status": "0x1",
                    "gasUsed": "0x2b7e6", "effectiveGasPrice": "0x5f5e100", "from": w,
                    "logs": self.logs((w, qty, paid), &pools, sent.iter().position(|raw| hash(raw) == p[0]).unwrap(), sent.len(), &p[0])})
            }
            "eth_getTransactionReceipt" | "eth_getTransactionByHash" => Value::Null,
            m => return json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": -32601, "message": format!("узел теста: {m}")}}),
        };
        json!({"jsonrpc": "2.0", "id": q["id"], "result": result})
    }
}

async fn serve(State(n): State<Arc<Node>>, Json(body): Json<Value>) -> Json<Value> {
    Json(match body {
        Value::Array(all) => all.iter().map(|q| n.answer(q)).collect(),
        q => n.answer(&q),
    })
}

pub async fn put(ctx: &Ctx, name: &str, scope: Scope, v: Value) {
    ctx.settings.set(name, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Площадка: пул CAKE–BTCB записи и R в промежуточных, кошелёк счёта, один канал. Головы идут сами.
pub async fn shop() -> (Parts, Arc<Node>) {
    shop_with(Way::Own).await
}

/// То же с выбранным путём продажи.
pub async fn shop_with(way: Way) -> (Parts, Arc<Node>) {
    let mut p = route_common::parts().await;
    route_common::mids_checked(&p);
    let got = route_common::load("tests/data/routes_2026-10-29");
    // Та же запись, что в route_common, но монета сделки — CAKE: прямой пул продажи за BTCB.
    let pool = route_common::v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, CAKE, BTCB);
    p.registry.put(pool);
    // Курс BTCB — USDT для меры глубины: такой пары в записи нет, запасы СОСТАВЛЕНЫ по её же ценам (CAKE–USDT 2,054 / CAKE–BTCB 26,806).
    let mut rate = p.registry.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).unwrap();
    let e24 = U256::from(10).pow(U256::from(24));
    (rate.coin, rate.ticker, rate.pool.reference) = (BTCB, "BTCB".into(), PoolRef::Contract(Address::repeat_byte(0x5a)));
    (rate.pool.token0, rate.pool.token1) = (USDT, BTCB);
    rate.pool.state = PoolState::V2 { reserve0: e24, reserve1: e24 * U256::from(13) };
    p.registry.put(rate);
    let node = Arc::new(Node { mined: AtomicBool::new(true), ..Default::default() });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(serve)).with_state(node.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    if way != Way::Own {
        through_net(&p, &node, way).await;
    }
    let ctx = &p.ctx;
    for (k, v) in [
        ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(100_000)), ("http.timeout_ms", json!(5000)), ("http.body_idle_ms", json!(5000)),
        ("http.total_ms", json!(5000)), ("http.max_body_bytes", json!(1_000_000)),
    ] {
        put(ctx, k, Scope::Global, v).await;
    }
    for (k, v) in [
        ("dex.swap_mode", json!("direct")), ("dex.gas_mode", json!("legacy")), ("dex.evm_chain_id", json!(56)),
        ("exec.dex_slippage_pct", json!("1")), ("dex.approve_unlimited", json!(false)), ("dex.permit2_expiration_s", json!(3600)), ("dex.deadline_s", json!(600)), ("dex.quoter_max_diff_pct", json!("0.1")),
        ("dex.inflow_wait_notify_s", json!(60)), ("transfer.max_time_s", json!(600)), ("feed.stale_after_ms", json!(600_000)), ("feed.max_block_age_ms", json!(600_000)),
        ("send.gas_price_markup_pct", json!("0")), ("send.gas_limit_margin_pct", json!("20")), ("send.max_wait_blocks", json!(5)),
        ("send.bundle_max_blocks", json!(2)), ("send.cancel_gas_bump_pct", json!("12.5")), ("send.cancel_max_gas_gwei", json!("5")),
        ("send.cancel_max_attempts", json!(3)), ("send.queue_max_wait_s", json!(30)), ("send.replaced_confirm_blocks", json!(3)),
        ("send.deposit_confirmations", json!(1)), ("send.exit_gas_cap_gwei", json!("5")), ("send.bundle_skip_single", json!(false)),
        ("risk.min_bnb_balance", json!("0.01")), ("dex.chain", json!("bsc")),
    ] {
        put(ctx, k, Scope::Venue(VENUE.into()), v).await;
    }
    for (k, v) in [
        ("channel.enabled", json!(true)), ("channel.url", json!(url)), ("channel.method", json!("single")), ("channel.min_gas_price_gwei", json!("0.05")),
        ("channel.tip_enabled", json!(false)),
    ] {
        put(ctx, k, Scope::Channel(if way == Way::Bundle { "club48" } else { "blockrazor" }.into()), v).await;
    }
    if way == Way::Bundle {
        put(ctx, "channel.method", Scope::Channel("club48".into()), json!("bundle")).await;
    }
    if way == Way::Own {
        put(ctx, "dex.router_mode", Scope::Venue(VENUE.into()), json!("classic")).await;
    }
    let pw = || Zeroizing::new("pw".to_string());
    ctx.vault.create(pw(), KDF).await.unwrap();
    // Ключ из примера EIP-155 (https://eips.ethereum.org/EIPS/eip-155).
    ctx.vault.change(pw(), "wallet.w1.key", Some(Zeroizing::new("46".repeat(32))), KDF).await.unwrap();
    ctx.settings.accounts().add("w1", "w1", "wallet.w1.key", "bsc_dex:w1", "тест").await.unwrap();
    if way == Way::Executor {
        ctx.settings.accounts().set_executor("w1", Some(EXECUTOR.to_string()), "тест").await.unwrap();
    }
    p.ctx = p.ctx.with_account("w1");
    *node.wallet.lock().unwrap() = arb::venues::bsc_dex::wallet::signer::address(&p.ctx).unwrap();
    for e in p.registry.snapshot() {
        p.checks.update_pool(&e.pool.reference, |f| (f.gas_approve_buy, f.gas_approve_sell) = (Some(45_000), Some(45_000)));
    }
    let (heads, n) = (p.heads.clone(), node.clone());
    let beat = move |number: u64| {
        let millis = chrono::Utc::now().timestamp_millis() as u64;
        heads.remember_time(number, BlockTime { secs: millis / 1000, millis });
        heads.observe(number);
    };
    beat(HEAD);
    tokio::spawn(async move {
        for number in HEAD + 1.. {
            while n.sent.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            beat(number);
        }
    });
    (p, node)
}

pub fn cake() -> Asset {
    Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) }
}

pub fn r() -> Cash {
    Cash::Token(Box::new(("BTCB".into(), BTCB)))
}

/// Пулы пути «монета — D — R» вместо записанных: цены составлены — CAKE 2 USDT, BTCB 20 USDT. Пул «D — R» записан стороной R, как у бота.
async fn through_net(p: &Parts, node: &Node, way: Way) {
    let e24 = U256::from(10).pow(U256::from(24));
    // `price` — единиц `base` за монету записи.
    let of = |coin: Address, ticker: &str, base: Address, at: Address, price: u64| {
        let mut e: Entry = p.registry.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).unwrap();
        (e.coin, e.ticker, e.pool.reference) = (coin, ticker.into(), PoolRef::Contract(at));
        // Порядок адресов пулов: CAKE < USDT < BTCB.
        let turned = coin > base;
        e.usdt = base;
        (e.pool.token0, e.pool.token1) = if turned { (base, coin) } else { (coin, base) };
        let (net, own) = (e24 * U256::from(price), e24);
        let (reserve0, reserve1) = if turned { (net, own) } else { (own, net) };
        e.pool.state = PoolState::V2 { reserve0, reserve1 };
        node.reserves.lock().unwrap().push((at, reserve0, reserve1));
        e
    };
    let all = if way == Way::Turned {
        vec![of(BTCB, "BTCB", CAKE, NET_R, 10)]
    } else {
        let (first, mut last) = (of(CAKE, "CAKE", USDT, CAKE_NET, 2), of(BTCB, "BTCB", USDT, NET_R, 20));
        if way != Way::Router {
            last.family = families::make("biswap", "v2_fork").unwrap();
        }
        vec![first, last]
    };
    p.registry.retain(|_| false);
    for e in all {
        let at = e.pool.reference.clone();
        p.registry.put(e);
        p.checks.update_pool(&at, |f| {
            (f.gas_buy, f.gas_sell) = (Some(120_000), Some(120_000));
            (f.quoter.buy, f.quoter.sell, f.taxes) = (Some(Ok(())), Some(Ok(())), Some(route_common::clean_taxes()));
        });
    }
    let some = json!("0x0000000000000000000000000000000000000098");
    for (k, v) in [
        ("dex.kind", json!("v2_fork")), ("dex.pool_enabled", json!(true)), ("dex.router", some.clone()), ("dex.factory", some.clone()), ("dex.v2_fee_source", json!("fixed")),
        ("dex.v2_fee_pct", json!("0.25")),
    ] {
        put(&p.ctx, k, Scope::Dex("biswap".into()), v).await;
    }
    for (k, v) in [
        ("dex.router_mode", json!("graph")), ("dex.route_paths_ttl_ms", json!(600_000)), ("dex.bundle_max_routers", json!(3)), ("dex.native_wrapped", json!(route_common::WBNB.to_string())),
        ("verify.max_price_drift_pct", json!("1")), ("verify.max_staleness_blocks", json!(100)), ("verify.timeout_ms", json!(5000)),
        ("smart.universal_router", json!("0x0000000000000000000000000000000000000099")), ("smart.permit2", json!("0x0000000000000000000000000000000000000099")),
        ("smart.mixed_quoter", json!("0x0000000000000000000000000000000000000097")),
    ] {
        put(&p.ctx, k, Scope::Venue(VENUE.into()), v).await;
    }
}

/// Замер налога перевода расчётной монеты — тем же кодом, что у бота (check/service_tax.rs run).
pub async fn net_tax_measured(p: &Parts) {
    let none = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    service_tax::deliver(&p.checks, &tx, service_tax::outcome(&p.checks, VenueId(VENUE.into()), "USDT", USDT, &Ok(none))).await;
}

/// Котировка за валюту `cash` и запрос продажи по ней; выход узла — выход котировки.
pub async fn ask(shop: &BscDex, node: &Node, cash: Cash) -> (TradeRequest, Decimal) {
    let paid = if cash == Cash::Base { USDT } else { BTCB };
    let q = shop.quote(&Pair::for_test(&cake(), cash.clone()), Side::Sell, Decimal::from(QTY)).await.unwrap();
    let route: DexRoute = q.route.clone().unwrap();
    let out: Decimal = route.legs.iter().map(|l| l.expected_out).sum();
    *node.out.lock().unwrap() = (out * Decimal::from(10u64.pow(18))).trunc().normalize().to_string().parse().unwrap();
    let at = |p: &PoolRef| match p {
        PoolRef::Contract(a) => *a,
        p => panic!("пул маршрута — не контракт: {p:?}"),
    };
    *node.way.lock().unwrap() = (route.legs.iter().flat_map(|l| &l.hops).map(|h| at(&h.pool)).collect(), paid);
    let req = TradeRequest {
        venue: VenueId(VENUE.into()), asset: cake(), side: Side::Sell, qty: Decimal::from(QTY), worst_price: OwnPx::for_test(q.avg_price * Decimal::new(99, 2)),
        deal_id: "770".into(), route: Some(route), exit_position: false, remeasure: None, cash, client_id: None,
    };
    (req, out)
}

pub async fn sell(shop: &BscDex, req: TradeRequest) -> GatewayResult<TradeResult> {
    tokio::time::timeout(Duration::from_secs(20), shop.trade(req)).await.expect("итог продажи не пришёл")
}
