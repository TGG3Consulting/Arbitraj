//! Файл: tests/multicur_sell_for_770.rs
//! Что проверяет: решение 770, П4.3 (review-p43 Н3, Н4) — сама продажа монеты за валюту возврата R от запроса до факта: одна транзакция, выход и минимум — R, факт —
//! в R; разбор исхода новым процессом, у которого ни списка монет, ни R в промежуточных; чужая живая подпись на монету — второй продажи нет.
//! Пул CAKE–BTCB — запись маршрута (route_common), роль R играет BTCB. Узел и канал — локальные: составные ответы по документации методов, выход обмена и квотера —
//! расчёт самого пула. Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex, axum. Моков бота нет.

mod route_common;
#[path = "../src/core/stack_depth.rs"]
#[allow(dead_code)]
mod stack_depth;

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
use arb::venues::bsc_dex::parts::Parts;
use axum::{Json, Router, extract::State, routing::post};
use route_common::{BTCB, CAKE, CAKE_BTCB_UNI, USDT};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use stack_depth::on_worker;
use zeroize::Zeroizing;

const HEAD: u64 = 24_000_000;
const QTY: u64 = 1000;
const VENUE: &str = "bsc_dex";

/// Узел и канал отправки.
#[derive(Default)]
struct Node {
    /// Выход обмена всего объёма, единицы R.
    out: Mutex<U256>,
    wallet: Mutex<Address>,
    /// Пулы маршрута по порядку и монета выхода.
    way: Mutex<(Vec<Address>, Address)>,
    /// Подписанные транзакции, пришедшие в канал.
    sent: Mutex<Vec<Vec<u8>>>,
    /// Методы запросов.
    calls: Mutex<Vec<String>>,
    mined: AtomicBool,
}

fn word(x: U256) -> String {
    format!("{x:064x}")
}

fn pad(a: Address) -> String {
    format!("0x{:0>64}", hex::encode(a))
}

impl Node {
    /// Перевод токена событием Transfer (EIP-20).
    fn moved(&self, token: Address, from: Address, to: Address, amount: U256, n: u64, hash: &Value) -> Value {
        json!({"address": token, "topics": ["0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef", pad(from), pad(to)], "data": format!("0x{}", word(amount)),
            "blockNumber": format!("{:#x}", HEAD + 1), "blockHash": B256::repeat_byte(1), "transactionHash": hash, "transactionIndex": "0x0",
            "logIndex": format!("{n:#x}"), "removed": false})
    }

    fn call(&self, input: &str) -> String {
        let (many, one) = (U256::from(10).pow(U256::from(30)), U256::from(1));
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
            "eth_getCode" => json!("0x60"),
            "eth_getTransactionCount" => json!(format!("{:#x}", 7 + if mined { sent.len() } else { 0 })),
            "eth_getBlockByNumber" => json!({"number": p[0], "hash": B256::repeat_byte(1), "timestamp": format!("{:#x}", chrono::Utc::now().timestamp()),
                "baseFeePerGas": "0x0", "extraData": "0x", "transactions": []}),
            "eth_call" => json!(self.call(p[0]["input"].as_str().or_else(|| p[0]["data"].as_str()).unwrap_or("0x00000000"))),
            // Проба плана: вызовы прошли, обмен последнего — событиями Swap пулов маршрута.
            "eth_simulateV1" => {
                let logs = |a: &Address| json!({"address": a, "topics": ["0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67"], "data": "0x"});
                let logs: Vec<Value> = self.way.lock().unwrap().0.iter().map(logs).collect();
                let one = |_: &Value| json!({"status": "0x1", "returnData": "0x", "gasUsed": "0x2b7e6", "logs": logs});
                json!([{"calls": p[0]["blockStateCalls"][0]["calls"].as_array().unwrap().iter().map(one).collect::<Vec<_>>()}])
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
                    "logs": [self.moved(CAKE, w, pools[0], qty, 0, &p[0]), self.moved(paid, pools[pools.len() - 1], w, *self.out.lock().unwrap(), 1, &p[0])]})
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

async fn put(ctx: &Ctx, name: &str, scope: Scope, v: Value) {
    ctx.settings.set(name, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e:?}"));
}

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Площадка: пул CAKE–BTCB записи и R в промежуточных, кошелёк счёта, один канал. Головы идут сами.
async fn shop() -> (Parts, Arc<Node>) {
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
    let ctx = &p.ctx;
    for (k, v) in [
        ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(100_000)), ("http.timeout_ms", json!(5000)), ("http.body_idle_ms", json!(5000)),
        ("http.total_ms", json!(5000)), ("http.max_body_bytes", json!(1_000_000)),
    ] {
        put(ctx, k, Scope::Global, v).await;
    }
    for (k, v) in [
        ("dex.router_mode", json!("classic")), ("dex.swap_mode", json!("direct")), ("dex.gas_mode", json!("legacy")), ("dex.evm_chain_id", json!(56)),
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
        put(ctx, k, Scope::Channel("blockrazor".into()), v).await;
    }
    let pw = || Zeroizing::new("pw".to_string());
    ctx.vault.create(pw(), KDF).await.unwrap();
    // Ключ из примера EIP-155 (https://eips.ethereum.org/EIPS/eip-155).
    ctx.vault.change(pw(), "wallet.w1.key", Some(Zeroizing::new("46".repeat(32))), KDF).await.unwrap();
    ctx.settings.accounts().add("w1", "w1", "wallet.w1.key", "bsc_dex:w1", "тест").await.unwrap();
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

fn cake() -> Asset {
    Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) }
}

fn r() -> Cash {
    Cash::Token(Box::new(("BTCB".into(), BTCB)))
}

/// Котировка за валюту `cash` и запрос продажи по ней; выход узла — выход котировки.
async fn ask(shop: &BscDex, node: &Node, cash: Cash) -> (TradeRequest, Decimal) {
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

async fn sell(shop: &BscDex, req: TradeRequest) -> GatewayResult<TradeResult> {
    tokio::time::timeout(Duration::from_secs(20), shop.trade(req)).await.expect("итог продажи не пришёл")
}

/// Продажа и её факт — в R: одна транзакция, в ней адрес R и минимум в R, расчётной монеты площадки нет.
#[test]
fn sale_for_r_from_request_to_fact() {
    on_worker(async {
        let (p, node) = shop().await;
        let shop = BscDex::of(p);
        let (req, out) = ask(&shop, &node, r()).await;
        let done = sell(&shop, req.clone()).await.unwrap_or_else(|e| panic!("{e:?}; {:?}", node.calls.lock().unwrap()));
        assert_eq!((done.filled_qty, &done.request.cash), (req.qty, &r()));
        assert_eq!((done.avg_price * done.filled_qty).round_dp(12), out.round_dp(12), "выручка — в BTCB");
        let sent = node.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let tx = TxEnvelope::decode_2718(&mut sent[0].as_slice()).unwrap();
        let data = hex::encode(tx.input());
        assert!(data.contains(&hex::encode(BTCB)) && data.contains(&hex::encode(CAKE)) && !data.contains(&hex::encode(USDT)));
        // Минимум — проверка баланса R после обмена (Universal Router BALANCE_CHECK_ERC20: владелец, токен, не меньше): баланс до обмена плюс минимум.
        let whom = format!("{}{}", pad(*node.wallet.lock().unwrap()).trim_start_matches("0x"), pad(BTCB).trim_start_matches("0x"));
        let at = data.find(&whom).expect("проверка баланса R") + whom.len();
        let min = U256::from_str_radix(&data[at..at + 64], 16).unwrap() - U256::from(10).pow(U256::from(30));
        let units = |x: Decimal| -> U256 { (x * Decimal::from(10u64.pow(18))).trunc().normalize().to_string().parse().unwrap() };
        assert!(min >= units(req.worst_price.get() * req.qty) && min <= units(out), "минимум {min}");
    });
}

/// Исход выясняет новый процесс: список монет пуст, R из промежуточных убрана. Итог — тот же.
#[test]
fn outcome_is_found_without_settings() {
    on_worker(async {
        let (p, node) = shop().await;
        let (ctx, wallet) = (p.ctx.clone(), *node.wallet.lock().unwrap());
        let shop = BscDex::of(p);
        let (req, _) = ask(&shop, &node, r()).await;
        let done = sell(&shop, req.clone()).await.unwrap_or_else(|e| panic!("{e:?}"));
        let chain = done.chain.clone().unwrap();
        // «Чем найти», как его пишет отправка: контекст обмена и факт транзакции.
        let mut parse = SwapCtx::swap(wallet, (CAKE, BTCB), (18, 18), &[], None, None);
        parse.chain = Some(chain.clone());
        let pend = arb::gateway::pending::PendingRef { parse: serde_json::to_value(parse).ok(), ..swap_ctx::seed(&chain, None) };
        drop(shop);
        put(&ctx, "dex.intermediate_enabled", Scope::Venue(VENUE.into()), json!(false)).await;
        let fresh = Parts::new(ctx);
        assert!(fresh.tokens.usdt(&fresh.ctx).is_err(), "расчётная монета новому процессу ещё не известна");
        // Голову новый процесс берёт своим опросом узла: в стенде опроса нет.
        let millis = chrono::Utc::now().timestamp_millis() as u64;
        fresh.heads.remember_time(HEAD + 2, BlockTime { secs: millis / 1000, millis });
        fresh.heads.observe(HEAD + 2);
        let found = BscDex::of(fresh).resolve_trade(req.clone(), &pend).await.unwrap_or_else(|e| panic!("{e:?}")).expect("квитанция есть");
        assert_eq!((found.avg_price, found.filled_qty, &found.request.cash), (done.avg_price, done.filled_qty, &r()));
    });
}

/// Предпроверка продажи подписывает суммы валютой продажи: за R — ею, за расчётную монету — ею. Симуляция узла прошла, а выхода не сообщила.
#[test]
fn presell_names_sale_currency() {
    on_worker(async {
        let (p, node) = shop().await;
        let shop = BscDex::of(p);
        for (cash, own, alien) in [(r(), "BTCB", "USDT"), (Cash::Base, "USDT", "BTCB")] {
            let (req, _) = ask(&shop, &node, cash).await;
            let e = shop.dex_presell(&req).await.err().expect("выхода симуляции нет");
            assert!(e.message.contains(own) && !e.message.contains(alien), "{own}: {e:?}");
        }
    });
}

/// В учёте — ордер другого исполнителя, который может быть жив: монета под его подписью. Продажа за R отказана до отправки, как и продажа за расчётную монету.
#[test]
fn live_foreign_signature_stops_the_sale() {
    on_worker(async {
        let (mut p, node) = shop().await;
        let dir = std::env::temp_dir().join(format!("arb-sell-for-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.sqlite");
        let open = || arb::storage::db::Db::open(&file).unwrap();
        let add = "INSERT INTO core_state(kind,id,body,updated_at) VALUES('settlement_action','tristero/тест','{','2026-12-30')";
        open().ledger().write(move |c| c.execute(add, [])).await.unwrap();
        // Индекс чужих ордеров читается при открытии базы.
        p.ctx.journal = Journal::new(open(), tokio::sync::broadcast::channel(8).0);
        let ctx = p.ctx.clone();
        let shop = BscDex::of(p);
        let (req, _) = ask(&shop, &node, r()).await;
        // Tristero работает в сети 42161 (venues/bsc_dex/tristero/accepted.json): в прочих его записи никого не держат. Проверка стоит до газа и узла.
        put(&ctx, "dex.evm_chain_id", Scope::Venue(VENUE.into()), json!(42161)).await;
        for cash in [r(), Cash::Base] {
            let e = sell(&shop, TradeRequest { cash, ..req.clone() }).await.expect_err("вторая продажа");
            assert_eq!(e.code, ErrorCode::InsufficientBalance, "{e:?}");
            assert!(e.message.contains("не читается"), "{}", e.message);
        }
        assert!(node.sent.lock().unwrap().is_empty());
    });
}

/// Глубина стека одной продажи от запроса до факта за валюту `cash`. Узел и канал — в своей среде: на потоке замера только продажа.
fn depth(cash: Cash) -> usize {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(32 << 20).enable_all().build().unwrap();
    let (shop, req, node) = rt.block_on(rt.spawn(async move {
        let (p, node) = shop().await;
        let shop = BscDex::of(p);
        let (req, _) = ask(&shop, &node, cash).await;
        (shop, req, node)
    })).unwrap();
    let (depth, _) = stack_depth::measure(move || async move {
        sell(&shop, req).await.unwrap_or_else(|e| panic!("{e:?}"));
    });
    assert_eq!(node.sent.lock().unwrap().len(), 1);
    depth
}

/// Продажа за R не глубже обычной в той же сборке. Замер 30.12 (прогон 52763192666), весь путь адаптера от запроса до факта: сборка бота — за D 1043 КиБ,
/// за R 972; отладочная — 5478 и 5289. Поток бота — 4 МиБ (src/runtime.rs WORKER_STACK), ядро над адаптером — до 548 (docs/DECISIONS.md, решение 671).
#[test]
fn sale_for_r_is_not_deeper_than_for_d() {
    let (d, r) = (depth(Cash::Base), depth(r()));
    println!("стек продажи: за D {} КиБ, за R {} КиБ", d >> 10, r >> 10);
    assert!(r <= d + d / 20, "за R {r}, за D {d}");
}
