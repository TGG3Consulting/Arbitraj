//! Файл: tests/multicur_dex_out_770.rs
//! Что проверяет: решение 770, П4.3.
//! 1. Продажа монеты за валюту возврата R (venue_sell_for.rs): котировка, снимок и минимум — в R; память подбора и книга глубин остаются про расчётную монету;
//!    чужие источники в выборе не участвуют, причина названа; продажа за расчётную монету — прежняя. Пулы — запись маршрута CAKE (route_common), роль R
//!    играет BTCB: у неё в записи свои пулы с CAKE и с обёрткой.
//! 2. Н1: котировка обмена валюты возврата не ждёт узел: разрешение кошелька, которого нет в памяти, — «газ approve нужен», а
//!    читает его фон в общую память; дальше расчёты берут его оттуда, после транзакции кошелька оно дочитывается само (wallet/allow_cache.rs quiet).
//!
//! Узел — локальный: отвечает на allowance числом теста и помнит запросы.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex, tests/route_common.

mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use alloy_primitives::{Address, U256};
use arb::core::types::{Asset, Cash, OwnPx, Pair, PoolRef, PoolState, Quote, RouteMode, Side, TokenTaxes, TradeRequest, VenueId};
use arb::gateway::contract::Venue;
use arb::gateway::errors::ErrorCode;
use arb::gateway::quote_purpose::{self, Purpose};
use arb::gateway::quote_stage::{final_scope, memory_only};
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::check::service_tax;
use arb::venues::bsc_dex::exec::{order, trade};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::venue_sell_for;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::wallet::allow_cache::Allowances;
use route_common::{BTCB, CAKE, USDT};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

/// Узел: сколько спросили, что отвечает, молчит ли (0 разрешений), сбоит ли.
struct Node {
    asked: AtomicUsize,
    value: AtomicUsize,
    gate: Semaphore,
    broken: AtomicBool,
}

impl Node {
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

async fn node(value: usize) -> (Arc<Node>, Ctx) {
    let ctx = route_common::ctx().await;
    (wired(&ctx, value).await, ctx)
}

/// Узел и его адрес — в настройки окружения.
async fn wired(ctx: &Ctx, value: usize) -> Arc<Node> {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let n = Arc::new(Node { asked: AtomicUsize::new(0), value: AtomicUsize::new(value), gate: Semaphore::new(0), broken: AtomicBool::new(false) });
    let me = n.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let me = me.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let k = s.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..k]).to_string();
                let v: Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null);
                me.asked.fetch_add(1, Ordering::SeqCst);
                let _pass = me.gate.acquire().await.unwrap();
                // Одно число на все слова ответа: сумма и срок Permit2 — тоже оно.
                let word = format!("{:064x}", me.value.load(Ordering::SeqCst));
                let body = if me.broken.load(Ordering::SeqCst) {
                    json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32000, "message": "составлено: сбой узла"}})
                } else if v["method"] == "eth_gasPrice" {
                    json!({"jsonrpc": "2.0", "id": v["id"], "result": "0x5f5e100"})
                } else {
                    json!({"jsonrpc": "2.0", "id": v["id"], "result": format!("0x{word}{word}{word}")})
                };
                let body = body.to_string();
                let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
                let _ = s.write_all(format!("{head}\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    for (k, v) in [
        ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(1000)), ("http.timeout_ms", json!(60_000)),
        ("http.body_idle_ms", json!(60_000)), ("http.total_ms", json!(60_000)), ("http.max_body_bytes", json!(1_000_000)),
    ] {
        ctx.settings.set(k, Scope::Global, Some(v), "тест").await.unwrap();
    }
    n
}

const R: Address = Address::repeat_byte(1);
const WALLET: Address = Address::repeat_byte(2);
const PERMIT2: Address = Address::repeat_byte(3);
const ROUTER: Address = Address::repeat_byte(4);

/// Один расчёт: своя тихая копия памяти, разрешение исполнителю и пара Permit2. Дольше секунды — ждал узел.
async fn calc(shared: &Allowances, ctx: &Ctx) -> (U256, U256) {
    let work = async {
        let copy = shared.quiet(ctx, true);
        let own = copy.erc20(ctx, R, WALLET, ROUTER).await.unwrap();
        (own, copy.read(ctx, R, WALLET, PERMIT2, ROUTER).await.unwrap().permit2)
    };
    tokio::time::timeout(Duration::from_secs(1), work).await.expect("расчёт ждал узел")
}

async fn until(what: &str, ok: impl AsyncFn() -> bool) {
    for _ in 0..500 {
        if ok().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}");
}

#[tokio::test]
async fn swap_quote_never_waits_for_node() {
    let (node, ctx) = node(500).await;
    let shared = Allowances::default();
    let (none, some) = ((U256::ZERO, U256::ZERO), (U256::from(500), U256::from(500)));
    assert_eq!(calc(&shared, &ctx).await, none, "узел молчит — разрешения считаются отсутствующими");
    assert_eq!(calc(&shared, &ctx).await, none);
    node.gate.add_permits(1000);
    until("разрешения в общей памяти", async || calc(&shared, &ctx).await == some).await;
    // allowance исполнителю и пара Permit2 — три вопроса, сколько бы расчётов ни прошло.
    assert_eq!(node.asked(), 3);
    for _ in 0..2 {
        assert_eq!(calc(&shared, &ctx).await, some);
    }
    assert_eq!(node.asked(), 3, "два расчёта подряд — ноль чтений узла");
    // Транзакция кошелька: память дочитывается сама, до следующего расчёта.
    node.value.store(700, Ordering::SeqCst);
    shared.clear();
    until("перечитано", async || node.asked() == 6).await;
    let now = (U256::from(700), U256::from(700));
    until("новые разрешения", async || calc(&shared, &ctx).await == now).await;
    assert_eq!(node.asked(), 6);
}

/// Сбой узла не запоминается: следующий расчёт спросит снова. Обычный снимок (решение 217) узел ждёт, как раньше.
#[tokio::test]
async fn failed_read_is_asked_again_and_plain_copy_still_waits() {
    let (node, ctx) = node(500).await;
    node.gate.add_permits(1000);
    node.broken.store(true, Ordering::SeqCst);
    let shared = Allowances::default();
    calc(&shared, &ctx).await;
    until("узел ответил сбоем", async || node.asked() >= 2).await;
    node.broken.store(false, Ordering::SeqCst);
    until("спросили снова", async || calc(&shared, &ctx).await == (U256::from(500), U256::from(500))).await;
    let fresh = Allowances::default();
    let before = node.asked();
    assert_eq!(fresh.snapshot().erc20(&ctx, R, WALLET, ROUTER).await.unwrap(), U256::from(500));
    assert_eq!(node.asked(), before + 1);
}

fn cake() -> Asset {
    Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) }
}

fn token(ticker: &str, address: Address) -> Cash {
    Cash::Token(Box::new((ticker.into(), address)))
}

fn on(cash: Cash) -> Pair {
    Pair::for_test(&cake(), cash)
}

/// Ключ кошелька строки «Пробы и сигналы» — составной, денег на нём нет.
const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

async fn wallet(ctx: &Ctx) {
    let pw = || Zeroizing::new("pw".to_string());
    ctx.vault.create(pw(), KDF).await.unwrap();
    ctx.vault.change(pw(), "wallet.test.key", Some(Zeroizing::new(format!("0x{}", "11".repeat(32)))), KDF).await.unwrap();
    let a = ctx.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "тест", "wallet.test.key", "bsc_dex", "тест").await.unwrap();
    a.map_set(arb::settings::accounts::ROW_PROBE, Some(&id), "тест").await.unwrap();
}

/// Площадка на пулах записи: режим графа, свежая голова, цена газа — от узла.
async fn shop() -> (Parts, BscDex) {
    let (p, shop, _) = shop_at().await;
    (p, shop)
}

/// То же вместе с узлом.
async fn shop_at() -> (Parts, BscDex, Arc<Node>) {
    let p = route_common::parts().await;
    route_common::mids_checked(&p);
    route_common::channel(&p, "club48", "bundle").await;
    wallet(&p.ctx).await;
    let node = wired(&p.ctx, 0).await;
    node.gate.add_permits(100_000);
    for (k, v) in [
        ("dex.router_mode", json!("graph")), ("dex.swap_mode", json!("direct")), ("dex.gas_mode", json!("legacy")), ("dex.size_quote_memory", json!("on")),
        ("dex.route_paths_ttl_ms", json!(600_000)), ("dex.native_wrapped", json!(route_common::WBNB.to_string())), ("dex.native_ticker", json!("BNB")),
        ("exec.dex_slippage_pct", json!("1")), ("send.gas_price_markup_pct", json!("0")), ("feed.stale_after_ms", json!(600_000)), ("feed.max_block_age_ms", json!(600_000)),
        ("dex.approve_unlimited", json!(false)), ("dex.permit2_expiration_s", json!(3600)),
    ] {
        p.ctx.settings.set(k, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    for e in p.registry.snapshot() {
        p.checks.update_pool(&e.pool.reference, |f| (f.gas_approve_buy, f.gas_approve_sell) = (Some(45_000), Some(45_000)));
    }
    let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
    p.heads.observe(100);
    p.heads.remember_time(100, arb::venues::bsc_dex::node::head_age::BlockTime { secs: now / 1000, millis: now });
    (p.clone(), BscDex::of(p), node)
}

const QTY: Decimal = Decimal::ONE_THOUSAND;

/// Котировка без момента: две одинаковые равны.
fn body(q: &Quote) -> Value {
    let mut v = serde_json::to_value(q).unwrap();
    v["at"] = Value::Null;
    v
}

/// Котировка точки подбора объёма: с назначением «подбор» работает память котировок.
async fn sized(shop: &BscDex, cash: Cash) -> Quote {
    quote_purpose::scope(Purpose::Size, shop.quote_for_size(&on(cash), Side::Sell, QTY)).await.unwrap()
}

/// Продажа за R и за расчётную монету не путаются: ни в памяти подбора, ни в книге глубин, ни в отпечатке сигнала.
#[tokio::test]
async fn quote_for_r_is_not_cached_as_d() {
    let (p, shop) = shop().await;
    let r = token("BTCB", BTCB);
    let d1 = sized(&shop, Cash::Base).await;
    let calcs = p.registry.depth().calcs();
    let got = sized(&shop, r.clone()).await;
    assert_eq!((&got.cash, got.fillable_qty), (&r, QTY));
    // Цены пулов записи: CAKE–USDT 2,0544 и CAKE–BTCB 26,806 с комиссией 1 % — такая эта запись; ниже них — комиссия и сдвиг цены.
    let near = |x: Decimal, top: &str| x < top.parse().unwrap() && x > top.parse::<Decimal>().unwrap() * Decimal::new(98, 2);
    assert!(near(d1.avg_price, "2.0555") && near(got.avg_price, "26.806"), "{} {}", d1.avg_price, got.avg_price);
    let last = got.route.as_ref().unwrap().legs.iter().map(|l| l.expected_out).sum::<Decimal>();
    assert!((last / QTY / got.avg_price - Decimal::ONE).abs() < Decimal::new(1, 6), "выход маршрута — в BTCB");
    let d2 = sized(&shop, Cash::Base).await;
    assert_eq!(body(&d1), body(&d2));
    assert_eq!(p.registry.depth().calcs(), calcs, "глубина пулов не пересчитана: она — в расчётной монете и при продаже за R");
    assert!(shop.signal_epoch(&on(r)).is_none());
}

/// Снимок момента решения считает то же, что живая котировка, и подписывает цену валютой продажи.
#[tokio::test]
async fn snapshot_sells_for_r_too() {
    let (_, shop) = shop().await;
    let pair = on(token("BTCB", BTCB));
    let live = shop.quote(&pair, Side::Sell, QTY).await.unwrap();
    let shot = shop.quote_snapshot(&pair, Side::Sell).await.unwrap().quote(QTY).await.unwrap();
    assert_eq!((shot.avg_price, &shot.cash), (live.avg_price, pair.cash()));
    assert_eq!(shop.quote_fills(&pair, Side::Sell, QTY).await.unwrap(), QTY);
}

/// Путь к R и перевод газа идут только через расчётную монету: у R один пул, с USDT. Снимок берёт с собой и его, и «обёртка — USDT» — и считает то же, что
/// живая котировка. Резервы пула R составлены: 2 USDT за R.
#[tokio::test]
async fn snapshot_reaches_r_through_net_currency() {
    let (p, shop) = shop().await;
    let r = Address::repeat_byte(0xee);
    let mut pool = p.registry.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).unwrap();
    let e24 = U256::from(10).pow(U256::from(24));
    (pool.coin, pool.ticker, pool.pool.reference) = (r, "R".into(), PoolRef::Contract(Address::repeat_byte(0x5b)));
    (pool.pool.token0, pool.pool.token1) = (USDT, r);
    pool.pool.state = PoolState::V2 { reserve0: e24 * U256::from(2), reserve1: e24 };
    let at = pool.pool.reference.clone();
    p.registry.put(pool);
    p.checks.update_pool(&at, |f| {
        (f.gas_buy, f.gas_sell, f.gas_approve_buy, f.gas_approve_sell) = (Some(120_000), Some(120_000), Some(45_000), Some(45_000));
        (f.quoter.buy, f.quoter.sell, f.taxes) = (Some(Ok(())), Some(Ok(())), Some(route_common::clean_taxes()));
    });
    let mut mids = p.mids.active(&p.ctx);
    mids.push(Mid { address: r, ticker: "R".into() });
    p.mids.set(mids);
    route_common::mids_checked(&p);
    p.tokens.remember_decimals(r, 18);
    for (k, v) in [("dex.route_gas_aware", json!(true)), ("dex.route_max_hops", json!(2))] {
        p.ctx.settings.set(k, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    let pair = on(token("R", r));
    p.ctx.settings.set("dex.router_mode", Scope::Venue("bsc_dex".into()), Some(json!("classic")), "тест").await.unwrap();
    // Налог перевода расчётной монеты бот меряет отдельно (check/service_tax.rs); до замера через неё не ходят.
    let e = shop.quote(&pair, Side::Sell, QTY).await.err().unwrap();
    assert!(e.message.contains("USDT: налоги промежуточной монеты не проверены"), "{}", e.message);
    let none = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    service_tax::deliver(&p.checks, &tx, service_tax::outcome(&p.checks, VenueId("bsc_dex".into()), "USDT", USDT, &Ok(none))).await;
    // Прямой режим — первым: путей графа в памяти нет, снимок собирает пулы сам, до живой котировки.
    for mode in ["classic", "graph"] {
        p.ctx.settings.set("dex.router_mode", Scope::Venue("bsc_dex".into()), Some(json!(mode)), "тест").await.unwrap();
        let shot = shop.quote_snapshot(&pair, Side::Sell).await.unwrap().quote(QTY).await.unwrap_or_else(|e| panic!("{mode}: {}", e.message));
        let live = shop.quote(&pair, Side::Sell, QTY).await.unwrap();
        // CAKE — 2,0544 USDT, то есть 1,027 R без комиссий.
        assert!(live.avg_price > Decimal::ONE && live.avg_price < Decimal::new(103, 2), "{mode}: {}", live.avg_price);
        assert_eq!(shot.avg_price, live.avg_price, "{mode}");
    }
}

/// Минимум выхода ордера — в R: её адрес и знаки, цена запроса — в ней же.
#[tokio::test]
async fn minimum_is_in_r() {
    let (p, shop) = shop().await;
    let r = token("BTCB", BTCB);
    let quote = shop.quote(&on(r.clone()), Side::Sell, QTY).await.unwrap();
    let req = TradeRequest {
        venue: VenueId("bsc_dex".into()), asset: cake(), side: Side::Sell, qty: QTY, worst_price: OwnPx::for_test(quote.avg_price * Decimal::new(99, 2)),
        deal_id: "тест".into(), route: quote.route.clone(), exit_position: true, remeasure: None, cash: r.clone(), client_id: None,
    };
    let q = venue_sell_for::quoting(&p, &r, Side::Sell).unwrap().unwrap();
    // Путь к R может идти через расчётную монету, через саму R — нет.
    let mids: Vec<Address> = q.mids.active(&p.ctx).iter().map(|m| m.address).collect();
    assert!(mids.contains(&USDT) && !mids.contains(&BTCB), "{mids:?}");
    // Знаки у R свои: минимум считается в них.
    p.tokens.remember_decimals(BTCB, 8);
    let (coin, out, decs) = trade::sides(&q, &req).await.unwrap();
    assert_eq!((coin, out, decs), (CAKE, BTCB, (18, 8)));
    let e = p.registry.by_pair(CAKE, USDT).remove(0);
    let sum = QTY * quote.avg_price;
    let min = order::order(&q.ctx, &req, &e, QTY, (QTY, sum), decs).unwrap().min_out;
    let want = (sum * Decimal::new(99, 2) * Decimal::from(100_000_000)).trunc();
    assert_eq!(min.to_string(), want.normalize().to_string());
}

/// Чужие источники считают в расчётной монете: в выборе за R их нет, причина — в котировке; их маршрут в запросе — отказ.
#[tokio::test]
async fn foreign_sources_are_skipped_with_reason() {
    let (p, shop) = shop().await;
    p.ctx.settings.set("exec.via_kyber", Scope::Venue("bsc_dex".into()), Some(json!(true)), "тест").await.unwrap();
    let r = token("BTCB", BTCB);
    let q = final_scope(shop.quote(&on(r.clone()), Side::Sell, QTY)).await.expect("KyberSwap не спрашивается");
    assert_eq!(q.pick.as_deref(), Some("продажа за BTCB — только свои пулы: KyberSwap, RFQ и агрегаторы считают в USDT и в выборе не участвуют"));
    assert!(shop.quote_local(&on(r.clone()), Side::Sell));
    let mut route = q.route.clone().unwrap();
    route.mode = RouteMode::Rfq(Default::default());
    let req = TradeRequest {
        venue: VenueId("bsc_dex".into()), asset: cake(), side: Side::Sell, qty: QTY, worst_price: OwnPx::for_test(q.avg_price), deal_id: "тест".into(),
        route: Some(route), exit_position: true, remeasure: None, cash: r.clone(), client_id: None,
    };
    let e = shop.dex_presell(&req).await.err().unwrap();
    assert_eq!((e.code, e.message.contains("маршрут внешнего источника платит расчётной монетой")), (ErrorCode::NoRoute, true), "{}", e.message);
    // Покупка за R и R вне промежуточных — отказ с причиной.
    assert_eq!(shop.quote(&on(r), Side::Buy, QTY).await.err().unwrap().code, ErrorCode::NotApplicable);
    let e = shop.quote(&on(token("USDC", Address::repeat_byte(9))), Side::Sell, QTY).await.err().unwrap();
    assert!(e.message.contains("добавьте USDC в промежуточные монеты сети"), "{}", e.message);
}

/// Продажа за расчётную монету — прежняя: та же котировка, что у окружения без валюты, и когда R названа её же адресом.
#[tokio::test]
async fn sale_for_d_unchanged() {
    let (p, shop) = shop().await;
    let was = p.quoting().quote(&cake(), Side::Sell, QTY).await.unwrap();
    assert!(was.cash.is_base() && was.pick.is_none());
    for cash in [Cash::Base, token("USDT", USDT)] {
        assert!(venue_sell_for::quoting(&p, &cash, Side::Sell).unwrap().is_none());
        assert_eq!(body(&shop.quote(&on(cash), Side::Sell, QTY).await.unwrap()), body(&was));
    }
}

/// Сравнение валют продажи и обмен на кошельке берут снимок «без узла»: разрешения дочитал фон — и дальше котировка, даже финальная, не шлёт узлу ничего. Пул,
/// чья цена требует симуляции кошелька (WhiteSwap), в таком снимке не участвует; обычная финальная котировка узел о нём спрашивает, как раньше.
#[tokio::test]
async fn memory_only_snapshot_asks_node_nothing() {
    let (p, shop, node) = shop_at().await;
    let mut white = p.registry.by_pair(CAKE, USDT).remove(0);
    white.family = arb::venues::bsc_dex::pools::families::make("whiteswap", "v2_whiteswap").unwrap();
    white.pool.reference = arb::core::types::PoolRef::Contract(Address::repeat_byte(0x77));
    p.registry.put(white);
    for cash in [Cash::Base, token("BTCB", BTCB)] {
        // Цена газа и разрешения — в памяти: первая живая котировка и первый снимок их прочли.
        let _ = shop.quote(&on(cash.clone()), Side::Sell, QTY).await;
        let quiet = async || memory_only(shop.quote_snapshot(&on(cash.clone()), Side::Sell)).await.unwrap();
        final_scope(quiet().await.quote(QTY)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let was = node.asked();
        for _ in 0..3 {
            final_scope(quiet().await.quote(QTY)).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(node.asked(), was, "{cash:?}");
    }
    let was = node.asked();
    let _ = final_scope(shop.quote(&on(Cash::Base), Side::Sell, QTY)).await;
    assert!(node.asked() > was, "живая финальная котировка спрашивает узел о пуле с симуляцией");
}

/// Память разрешений не растёт с торговлей: разрешение продаваемой монеты после транзакции кошелька само не перечитывается, валют возврата — не больше предела.
#[tokio::test]
async fn only_return_currencies_are_read_again() {
    let (node, ctx) = node(500).await;
    node.gate.add_permits(100_000);
    let shared = Allowances::default();
    let ask = async |token: u8, keep: bool| shared.quiet(&ctx, keep).erc20(&ctx, Address::repeat_byte(token), WALLET, ROUTER).await.unwrap();
    for coin in 10..60 {
        ask(coin, false).await;
    }
    ask(1, true).await;
    until("прочитаны монеты и валюта", async || node.asked() == 51).await;
    assert_eq!(shared.kept(), 1);
    shared.clear();
    until("валюта перечитана", async || node.asked() == 52).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(node.asked(), 52, "монеты — только по новому спросу");
    until("монета — по спросу", async || ask(10, false).await == U256::from(500)).await;
    assert_eq!(node.asked(), 53);
    for cur in 100..200 {
        ask(cur, true).await;
    }
    assert_eq!(shared.kept(), 32, "предел размера");
}

/// Живой котировки за R ещё не было — путей к ней в памяти нет: снимок не ждёт и не врёт в большую сторону, а пути ищет фон. Дальше снимок равен живой котировке.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paths_for_r_are_found_in_background() {
    let (_, shop) = shop().await;
    // Цену газа в память кладёт обычная котировка, за расчётную монету.
    shop.quote(&on(Cash::Base), Side::Sell, QTY).await.unwrap();
    let pair = on(token("BTCB", BTCB));
    let price = async || {
        let shot = memory_only(shop.quote_snapshot(&pair, Side::Sell)).await.unwrap();
        final_scope(shot.quote(QTY)).await.map(|q| q.avg_price).unwrap_or_default()
    };
    let first = price().await;
    let mut last = first;
    for _ in 0..300 {
        last = price().await;
        if last > first {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(last > first, "{first} {last}");
    assert_eq!(last, shop.quote(&pair, Side::Sell, QTY).await.unwrap().avg_price);
}
