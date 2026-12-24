//! Файл: tests/dexdex_universe_wake.rs
//! Что проверяет: решение 563, этап 2в DEX ↔ DEX, суд по review-2c Б1 — сторож тем пробуждения спящих пулов вселенной
//! (pools/universe_wake_topics.rs): подписка пробуждения идёт без фильтра адреса, поэтому
//! 1. ни одна тема пробуждения ни одного вида из config/first_run_dex.json (все DEX сетей BSC, Base, Ethereum) не
//!    является темой обмена: Swap всех видов (V2, V3/Algebra/Elastic, PancakeSwap V3, V4, Infinity CL и Bin, Balancer V2,
//!    LB, Wombat), Sync (V2 и Solidly), LOG_SWAP Balancer V1, TokenPurchase/EthPurchase Uniswap V1, TokenExchange Curve,
//!    DODOSwap, Conversion/TokensTraded Bancor, Transfer ERC-20, Swap/BinSwapped Metric, Swap Umbrae; Metric и Umbrae будит
//!    только LiquidityAdded (решение 620);
//! 2. у видов, где у рынка тема ликвидности — обмен или Sync, пробуждение — настоящее добавление ликвидности: Solidly /
//!    Aero Basic — Mint пула (подпись как у V2), Balancer V1 — LOG_JOIN, Uniswap V1 — AddLiquidity;
//! 3. виды, у которых у рынка есть темы ликвидности (кроме исключённых: Bancor, Carbon, Mint Club, Rubicon),
//!    тем пробуждения не теряют;
//! 4. суд по перепроверке 2в П1: отложенные пробуждения (pools/universe_wake_defer.rs) на ключах логов записанного блока
//!    BSC (tests/data/receipts_2026-10-25, блок создания пары): без повторов, по порядку прихода, сверх предела — не
//!    берутся и считаются, разбор освобождает место; ключ лога (universe_wake::keys) содержит адрес пула-источника;
//! 5. П2: отложенные ключи (общие для сеансов — Later) переживают прерванный разбор (ждёт места в канале; прерван во
//!    время чтения uni_sleep — детерминированно: один поток блокирующих задач занят) и пересборку сеанса: следующий разбор отправляет спящих и только тогда снимает ключи —
//!    на настоящей SQLite universe.sqlite, спящие — пулы из записанных логов PoolCreated Hello V3
//!    (tests/data/first_run_dex_2026-11-26/hello_ethereum_directory.json, разбор universe_tail::parse).
//!
//! Подписи событий — канонические строки ABI (keccak256 считается здесь, независимо от кода):
//! IUniswapV2Pair.sol, IUniswapV3PoolEvents.sol, IPancakeV3Pool, IPoolManager.sol (v4-core), ICLPoolManager.sol /
//! IBinPoolManager.sol (infinity-core), IVault.sol (Balancer V2), BPool.sol (Balancer V1), uniswap_exchange.vy (V1),
//! Curve StableSwap (TokenExchange), DODO V2 (DODOSwap), velodrome IPool.sol (Sync, Mint).
//! Кто вызывает: cargo test.
//! От чего зависит: config/first_run_dex.json, tests/receipts_common, arb::venues::bsc_dex::pools::{families, events,
//! universe_wake_topics, universe_wake_defer, universe_wake}.

mod receipts_common;

use std::collections::HashSet;

use alloy_primitives::{B256, keccak256};
use serde_json::Value;

use arb::venues::bsc_dex::node::receipts_chain::logs_of;
use arb::venues::bsc_dex::pools::universe_wake_defer::Deferred;
use arb::venues::bsc_dex::pools::{events, families, universe_wake, universe_wake_topics};

/// Темы обмена (канонические подписи событий).
fn swap_topics() -> HashSet<B256> {
    [
        "Swap(address,uint256,uint256,uint256,uint256,address)",
        "Sync(uint112,uint112)",
        "Sync(uint256,uint256)",
        "Swap(address,address,int256,int256,uint160,uint128,int24)",
        "Swap(address,address,int256,int256,uint160,uint128,int24,uint128,uint128)",
        "Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24)",
        "Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24,uint16)",
        "Swap(bytes32,address,int128,int128,uint24,uint24,uint16)",
        "Swap(bytes32,address,address,uint256,uint256)",
        "Swap(address,address,uint24,bytes32,bytes32,uint24,bytes32,bytes32)",
        "Swap(address,address,address,uint256,uint256,address)",
        "Swap(address,uint256,uint256,uint256,uint256,address,bool)",
        "LOG_SWAP(address,address,address,uint256,uint256)",
        "TokenPurchase(address,uint256,uint256)",
        "EthPurchase(address,uint256,uint256)",
        "TokenExchange(address,int128,uint256,int128,uint256)",
        "TokenExchangeUnderlying(address,int128,uint256,int128,uint256)",
        "TokenExchange(address,uint256,uint256,uint256,uint256)",
        "TokenExchange(address,uint256,uint256,uint256,uint256,uint256,uint256)",
        "DODOSwap(address,address,uint256,uint256,address,address)",
        "Conversion(address,address,address,uint256,uint256,int256)",
        "TokensTraded(bytes32,address,address,uint256,uint256,uint256,uint256,uint256,address)",
        "Transfer(address,address,uint256)",
        "BinSwapped(int256,uint256,uint256)",
        "Swap(address,address,uint256,uint256,uint256)",
        "Swap(address,address,uint256,uint256,uint24,bool)",
        "Swap(address,address,uint256,uint256,uint256,uint256,uint16)",
    ]
    .iter()
    .map(|s| keccak256(s.as_bytes()))
    .collect()
}

/// Виды всех DEX из таблицы первого запуска: (id, вид). Паника — файл не по формату.
fn kinds() -> Vec<&'static families::Family> {
    let rows: Vec<Value> = serde_json::from_reader(std::fs::File::open("config/first_run_dex.json").unwrap()).unwrap();
    rows.iter()
        .filter_map(|r| {
            let kind = r["settings"]["dex.kind"].as_str()?;
            families::make(r["id"].as_str()?, kind)
        })
        .collect()
}

#[test]
fn no_wake_topic_is_a_swap_topic() {
    let swaps = swap_topics();
    let all = kinds();
    assert!(all.len() > 200, "видов в таблице: {}", all.len());
    for f in &all {
        let wake = universe_wake_topics::of(f);
        for t in &wake {
            assert!(!swaps.contains(t), "{} ({:?}): тема пробуждения {t} — тема обмена", f.id, f.proto);
        }
        if f.proto == families::Proto::MetricOmm {
            let added = keccak256("LiquidityAdded(address,uint80,int256[],(int256,int256)[],uint256[])");
            assert_eq!(wake, vec![added], "{}: Metric — только добавление ликвидности", f.id);
        }
    }
}

#[test]
fn swap_like_market_topics_are_replaced_by_liquidity_adds() {
    let mint = keccak256("Mint(address,uint256,uint256)");
    let mut seen = HashSet::new();
    for f in kinds() {
        let wake = universe_wake_topics::of(f);
        let market = events::liquidity_topics(f);
        match f.proto {
            families::Proto::Solidly | families::Proto::SolidlyV1 | families::Proto::AeroBasic => {
                assert_eq!(wake, vec![mint], "{}: Solidly — Mint пула", f.id);
                seen.insert("solidly");
            }
            _ if format!("{:?}", f.variant) == "BalancerV1" => {
                assert_eq!(wake, vec![keccak256("LOG_JOIN(address,address,uint256)")], "{}", f.id);
                seen.insert("balancer_v1");
            }
            _ if format!("{:?}", f.variant) == "UniswapV1" => {
                assert_eq!(wake, vec![keccak256("AddLiquidity(address,uint256,uint256)")], "{}", f.id);
                seen.insert("uniswap_v1");
            }
            families::Proto::V2 if format!("{:?}", f.variant) == "Base" => {
                assert_eq!(wake, vec![mint], "{}: V2 — Mint пары", f.id);
            }
            _ => {}
        }
        let excluded = ["BancorLegacy", "BancorV3", "MintClub", "RubiconClassic", "Carbon"];
        let v = format!("{:?}", f.variant);
        let dropped = excluded.contains(&v.as_str());
        if !market.is_empty() && !dropped {
            assert!(!wake.is_empty(), "{} ({v}): темы ликвидности у рынка есть, пробуждения — нет", f.id);
        }
    }
    assert!(seen.contains("solidly") && seen.contains("balancer_v1") && seen.contains("uniswap_v1"), "{seen:?}");
}

#[test]
fn deferred_wakes_keep_order_dedup_and_bound_on_recorded_block() {
    let rec = receipts_common::load("responses.json");
    let n = rec["created"].as_u64().unwrap();
    let raw = logs_of(receipts_common::result(&rec, &format!("receipts {n}")).as_array().unwrap());
    let logs: Vec<alloy::rpc::types::Log> = raw.iter().map(|l| serde_json::from_value(l.clone()).unwrap()).collect();
    // Ключи в порядке прихода логов (адрес источника — как у спящего пула со своим адресом).
    let mut order: Vec<String> = Vec::new();
    for l in &logs {
        let k = universe_wake::keys(l);
        let own = format!("{:#x}", l.inner.address);
        assert!(k.contains(&own), "ключи лога без адреса источника");
        if !order.contains(&own) {
            order.push(own);
        }
    }
    assert!(order.len() >= 4 && logs.len() > order.len(), "логов {}, адресов {}", logs.len(), order.len());
    let cap = order.len() / 2;
    let mut d = Deferred::new(cap);
    let all: Vec<String> = logs.iter().map(|l| format!("{:#x}", l.inner.address)).collect();
    let lost = d.push(all.clone());
    assert_eq!(d.len(), cap, "повторы адресов не занимают место");
    assert_eq!(lost, all.iter().filter(|k| !order[..cap].contains(k)).count(), "не взято — только сверх предела");
    assert_eq!(d.push(order[..cap].to_vec()), 0, "уже отложенные — без повторов и без счёта");
    let first = d.take(2);
    assert_eq!(first, order[..2].to_vec(), "по порядку прихода");
    assert_eq!(d.push(order[cap..cap + 2].to_vec()), 0, "разбор освободил место");
    let rest = d.take(usize::MAX);
    assert_eq!(rest.len(), cap, "ждало {cap}");
    assert_eq!(&rest[rest.len() - 2..], &order[cap..cap + 2]);
    assert!(d.is_empty());
}

/// Окружение на SQLite в папке `d` (как tests/dexdex_universe.rs).
async fn ctx(d: &std::path::Path) -> arb::venues::bsc_dex::ctx::Ctx {
    use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = tokio::sync::broadcast::channel(64);
    let (jtx, _) = tokio::sync::broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = arb::settings::store::Store::load(db, changes, journal.clone()).await.unwrap();
    arb::venues::bsc_dex::ctx::Ctx {
        raw: RawLog::start(d.join("raw"), settings.clone()),
        pace: Default::default(),
        failover: Default::default(),
        evm_chain: Default::default(),
        service: None,
        urgent: Default::default(),
        convert: false,
        universe: false,
        place: arb::venues::bsc_dex::ctx::Place::BSC,
        chains: Default::default(),
        account: None,
        index: Default::default(),
        settings,
        vault: arb::secrets::Vault::locked(d.join("secrets.enc")),
        http: reqwest::Client::new(),
        journal,
    }
}

/// Детерминированно (суд по П2): рантайм с ОДНИМ потоком блокирующих задач — пул tokio разбирает их по очереди; поток
/// занят задачей, которая ждёт нашего сигнала, поэтому чтение uni_sleep разбора гарантированно стоит в очереди, когда
/// разбор опрашивается один раз и бросается. База — настоящая universe.sqlite.
#[test]
fn deferred_wakes_survive_interrupted_drain_and_session_rebuild() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(interrupted_drain_and_rebuild());
}

async fn interrupted_drain_and_rebuild() {
    use arb::venues::bsc_dex::pools::{universe_store as store, universe_tail, universe_wake_defer::Later};
    use std::future::Future;
    use std::time::Duration;
    let d = std::env::temp_dir().join(format!("arb-dexdex-wake-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    let v: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/data/first_run_dex_2026-11-26/hello_ethereum_directory.json").unwrap(),
    )
    .unwrap();
    let logs: Vec<alloy::rpc::types::Log> = serde_json::from_value(v["events"].clone()).unwrap();
    let src = universe_tail::Source {
        address: "0x26aaa70d55fd0988eb9528884c5cd90c95ae0fdf".parse().unwrap(),
        topic: {
            use alloy::sol_types::SolEvent;
            arb::venues::bsc_dex::pools::abi_v2v3::IV3Factory::PoolCreated::SIGNATURE_HASH
        },
        v4: false,
        family: families::make("hello_v3", "uniswap_v3").unwrap(),
    };
    let pools = universe_tail::parse(&c, std::slice::from_ref(&src), &logs);
    assert!(pools.len() >= 3, "пулов в записи: {}", pools.len());
    store::set_sleep(&c, &pools).await.unwrap();
    let later = Later::default();
    {
        let mut l = later.lock().unwrap();
        l.set_cap(pools.len());
        assert_eq!(l.push(pools.iter().map(|p| p.sleep_key())), 0);
    }
    let total = pools.len();
    let len = |l: &Later| l.lock().unwrap().len();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tx.send(Vec::new()).await.unwrap();
    // Сеанс 1: канал полон — разбор ждёт места и прерывается (смена настроек): ничего не снято.
    assert!(tokio::time::timeout(Duration::from_millis(50), universe_wake::drain(&c, &later, 2, &tx)).await.is_err());
    assert_eq!(len(&later), total);
    // Место есть, но разбор прерван во время чтения uni_sleep (пересборка сеанса): ничего не снято и не отправлено.
    // Место есть; единственный поток блокирующих задач занят (ждёт сигнала) — чтение uni_sleep разбора встаёт в очередь
    // за ним. Один опрос: место в канале взято, чтение ждёт — и разбор брошен (пересборка сеанса).
    rx.recv().await.unwrap();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let busy = tokio::task::spawn_blocking(move || wait.recv());
    let mut f = Box::pin(universe_wake::drain(&c, &later, 2, &tx));
    let first = std::future::poll_fn(|cx| std::task::Poll::Ready(f.as_mut().poll(cx))).await;
    assert!(first.is_pending(), "чтение uni_sleep стоит в очереди потока базы");
    drop(f);
    go.send(()).unwrap();
    busy.await.unwrap().unwrap();
    assert_eq!(len(&later), total, "прерванный разбор не снимает ключи");
    assert!(rx.try_recv().is_err(), "прерванный разбор ничего не отправил");
    // Сеанс 2 — тот же список вселенной: разбор отправляет спящих первых ключей и снимает их.
    let first = later.lock().unwrap().peek(2);
    let (n, lost) = universe_wake::drain(&c, &later, 2, &tx).await.expect("канал открыт");
    assert_eq!((n, lost), (2, 0));
    let got = rx.recv().await.unwrap();
    let keys: Vec<String> = got.iter().map(|p| p.sleep_key()).collect();
    assert_eq!(keys, first, "отправлены спящие отложенных ключей по порядку");
    assert_eq!(len(&later), total - 2);
    let _ = std::fs::remove_dir_all(&d);
}
