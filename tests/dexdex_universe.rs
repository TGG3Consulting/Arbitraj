//! Файл: tests/dexdex_universe.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта) — источники пулов вселенной на записанных данных:
//! (1) хвост своего узла (pools/universe_tail.rs parse — общий разбор событий создания любых видов): настоящие логи PoolCreated фабрики Hello V3 Ethereum
//!     (tests/data/first_run_dex_2026-11-26/hello_ethereum_directory.json, eth_getLogs узла как есть) — пулы и токены из
//!     событий; лог другой фабрики и другой темы — пропуск; куски блоков (chunks) — без пропусков и наложений;
//! (2) отсев мёртвых пар (universe_enum.rs decode_alive) — настоящий ответ getReserves пары WBNB-USDT V2
//!     (tests/data/routes_2026-10-29) жив; откат — мёртв;
//! (3) хранение (universe_store.rs) на настоящей SQLite: повтор записи куска идемпотентен, место чтения переживает
//!     «перезапуск» (та же база);
//! (4) импорт без источника — причина NO_SOURCE (видимая, не тихая); вселенная — в отдельном файле universe.sqlite
//!     (суд по review-2 п. 5.2), замер записи 100 000 пулов;
//! (5) перечисление V2 по состоянию на записи своего узла (tools/bsc_record/dexdex_universe.py) — #[ignore], пока записи
//!     нет (нужна запись с сервера; dev-2.md).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::{universe_tail, universe_enum, universe_store, universe_import},
//! настоящая SQLite во временной папке.

use alloy::rpc::types::Log;
use alloy_primitives::{Address, Bytes, address};
use serde_json::Value;
use tokio::sync::broadcast;

use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::universe_store::{self as store, SRC_ENUM, SRC_TAIL, UniPool};
use arb::venues::bsc_dex::pools::{universe_enum, universe_import, universe_tail};

const HELLO: Address = address!("0x26aaa70d55fd0988eb9528884c5cd90c95ae0fdf");

/// Логи записи Hello V3 (как их вернул узел).
fn hello_logs() -> Vec<Log> {
    let v: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/data/first_run_dex_2026-11-26/hello_ethereum_directory.json").unwrap(),
    )
    .unwrap();
    serde_json::from_value(v["events"].clone()).unwrap()
}

/// Источник хвоста Hello V3 (вид uniswap_v3 — PoolCreated фабрики).
fn hello_src() -> Vec<universe_tail::Source> {
    use alloy::sol_types::SolEvent;
    vec![universe_tail::Source {
        address: HELLO,
        topic: arb::venues::bsc_dex::pools::abi_v2v3::IV3Factory::PoolCreated::SIGNATURE_HASH,
        v4: false,
        family: arb::venues::bsc_dex::pools::families::make("hello_v3", "uniswap_v3").unwrap(),
    }]
}

#[tokio::test]
async fn tail_parses_pool_created_from_recorded_logs() {
    let d = std::env::temp_dir().join(format!("arb-dexdex-uni-p-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    let logs = hello_logs();
    // Этап 2б: общий разбор (created_log::candidate_opt без встречного токена — пара из индексированных полей).
    let pools = universe_tail::parse(&c, &hello_src(), &logs);
    // В записи 26 событий, из них 20 — PoolCreated фабрики; прочие темы — пропуск.
    assert_eq!(pools.len(), 20);
    assert!(pools.iter().all(|p| !p.address.is_zero() && p.token0 < p.token1 && p.source == SRC_TAIL));
    assert!(pools.iter().all(|p| p.family == "hello_v3" && p.id.is_none()));
    let p = pools
        .iter()
        .find(|p| p.address == address!("0xa32528bee99a1c1db42dfafa5e640e00aef74c16"))
        .expect("пул из записанного события");
    assert_eq!(p.token0, address!("0x7607546645655d4e93ea6839a55339263b3e4986"));
    assert_eq!(p.token1, address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"));
    assert_eq!(p.block, 0x162efb0);
    // Источник не из списка — ничего.
    assert!(universe_tail::parse(&c, &[], &logs).is_empty());
}

#[test]
fn tail_chunks_cover_range_exactly() {
    let c = universe_tail::chunks(10, 20_009, 5_000);
    assert_eq!(c.first(), Some(&(10, 5_009)));
    for w in c.windows(2) {
        assert_eq!(w[0].1 + 1, w[1].0, "пропуск или наложение блоков");
    }
    assert_eq!(c.last().unwrap().1, 20_009);
    assert!(universe_tail::chunks(5, 4, 100).is_empty());
}

#[test]
fn dead_pairs_are_cut_by_reserves() {
    let v: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/routes_2026-10-29/responses.json").unwrap()).unwrap();
    let raw = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "WBNB-USDT v2 getReserves")
        .and_then(|r| r["response"]["result"].as_str())
        .unwrap();
    let live: universe_enum::Answer = Ok(Bytes::from(alloy_primitives::hex::decode(raw).unwrap()));
    assert!(universe_enum::decode_alive(&live));
    assert!(!universe_enum::decode_alive(&Err("откат".into())));
    // Слово адреса getPair/allPairs — разбор адреса; пустой ответ — None.
    assert!(universe_enum::decode_addr(&Ok(Bytes::new())).is_none());
}

/// Окружение на SQLite в папке `d` (та же папка — «перезапуск»).
async fn ctx(d: &std::path::Path) -> Ctx {
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    Ctx {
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

#[tokio::test]
async fn store_is_idempotent_and_survives_restart() {
    let d = std::env::temp_dir().join(format!("arb-dexdex-uni-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    {
        let c = ctx(&d).await;
        let pools: Vec<UniPool> = universe_tail::parse(&c, &hello_src(), &hello_logs());
        store::save_pools(&c, &pools).await.unwrap();
        store::save_pools(&c, &pools).await.unwrap();
        store::set_last(&c, "hello_v3", SRC_ENUM, 57).await.unwrap();
    }
    let c = ctx(&d).await;
    let pools: Vec<UniPool> = universe_tail::parse(&c, &hello_src(), &hello_logs());
    let mut got = store::load_pools(&c, "hello_v3").await.unwrap();
    got.sort_by_key(|p| p.address);
    let mut want = pools.clone();
    want.sort_by_key(|p| p.address);
    assert_eq!(got, want, "повтор куска дал дубли или потерю");
    assert_eq!(store::last(&c, "hello_v3", SRC_ENUM).await.unwrap(), Some(57));
    assert_eq!(store::last(&c, "hello_v3", SRC_TAIL).await.unwrap(), None);
    // Импорт: источника нет (до ответа Т5) — причина видна.
    assert_eq!(universe_import::state(&c), Err(universe_import::NO_SOURCE));
    // Суд по review-2 п. 5.2: вселенная — в отдельном файле universe.sqlite, в основной базе её строк нет.
    assert!(d.join("universe.sqlite").exists(), "нет отдельного файла вселенной");
    let main_rows: i64 = c
        .journal
        .db()
        .call(|x| x.query_row("SELECT COUNT(*) FROM venue_state WHERE kind LIKE 'uni_%'", [], |r| r.get(0)))
        .await
        .unwrap();
    assert_eq!(main_rows, 0, "записи вселенной попали в основную базу");
}

/// Замер (суд по review-2 п. 5.2): 100 000 пулов (размер BSC-куска × 1000) кусками по 100 — время транзакции куска и
/// размер файла universe.sqlite. Пулы — записанные события Hello V3 с подменённым адресом (форма записи та же).
/// Числа — в лог CI (строка «universe.sqlite замер:») и в отчёт этапа.
#[tokio::test]
async fn store_write_timing_on_separate_file() {
    let d = std::env::temp_dir().join(format!("arb-dexdex-uni-t-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    let base = universe_tail::parse(&c, &hello_src(), &hello_logs());
    let (n, chunk) = (100_000usize, 100usize);
    let mut worst = std::time::Duration::ZERO;
    let t0 = std::time::Instant::now();
    for k in 0..n / chunk {
        let part: Vec<UniPool> = (0..chunk)
            .map(|i| {
                let mut p = base[(k * chunk + i) % base.len()].clone();
                let mut a = [0u8; 20];
                a[12..].copy_from_slice(&((k * chunk + i) as u64).to_be_bytes());
                p.address = Address::from(a);
                p
            })
            .collect();
        let t = std::time::Instant::now();
        store::save_pools(&c, &part).await.unwrap();
        worst = worst.max(t.elapsed());
    }
    let all = t0.elapsed();
    let size = std::fs::metadata(d.join("universe.sqlite")).unwrap().len()
        + std::fs::metadata(d.join("universe.sqlite-wal")).map(|m| m.len()).unwrap_or(0);
    // Мимо захвата вывода тестов (как tests/bsc_dex_quote_cpu_stack.rs say) — строка видна в журнале прогона.
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "universe.sqlite замер: пулов {n}, кусок {chunk}, всего {} мс, кусок в среднем {} мкс, худший {} мкс, файл {} КБ",
        all.as_millis(),
        all.as_micros() / (n / chunk) as u128,
        worst.as_micros(),
        size / 1024
    );
    assert_eq!(store::load_pools(&c, "hello_v3").await.unwrap().len(), n);
}

#[test]
#[ignore = "нужна запись с сервера: python3 tools/bsc_record/dexdex_universe.py (dev-2.md)"]
fn enum_on_recorded_node_answers() {
    let dir = std::fs::read_dir("tests/data")
        .unwrap()
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("dexdex_universe_"))
        .expect("запись tests/data/dexdex_universe_<сеть>_<дата>/ не найдена");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("record.json")).unwrap()).unwrap();
    let answers = |key: &str| -> Vec<universe_enum::Answer> {
        let out = alloy_primitives::hex::decode(v[key]["result"].as_str().unwrap()).unwrap();
        let n = v[key]["calls"].as_u64().unwrap() as usize;
        arb::venues::bsc_dex::node::multicall::decode(&out, n).unwrap()
    };
    let pairs: Vec<Address> = answers("all_pairs").iter().filter_map(universe_enum::decode_addr).collect();
    assert_eq!(pairs.len() as u64, v["all_pairs"]["calls"].as_u64().unwrap(), "allPairs(i) не ответил");
    let alive = answers("reserves").iter().filter(|a| universe_enum::decode_alive(a)).count();
    assert_eq!(alive as u64, v["alive"].as_u64().unwrap(), "отсев мёртвых пар не совпал с записанным");
    let hub = answers("hub_pairs").iter().filter_map(universe_enum::decode_addr).filter(|a| !a.is_zero()).count();
    assert_eq!(hub as u64, v["hub_found"].as_u64().unwrap());
}

/// Этап 2б: хвост вселенной на записанных логах создания своего узла (коллектор --created): Balancer V2 TokensRegistered
/// (пулы двух токенов), V4/Infinity Initialize (синглтоны с PoolId), Algebra Pool — каждый лог источника даёт пул с
/// упорядоченной парой. До записи — #[ignore] (нужна запись с сервера; dev-2b.md).
#[tokio::test]
#[ignore = "нужна запись с сервера: python3 tools/bsc_record/dexdex_universe.py … --created «вид адрес событие» (dev-2b.md)"]
async fn tail_parses_recorded_creation_logs_of_all_kinds() {
    use alloy_primitives::B256;
    let dir = std::fs::read_dir("tests/data")
        .unwrap()
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("dexdex_universe_"))
        .expect("запись tests/data/dexdex_universe_<сеть>_<дата>/ не найдена");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("record.json")).unwrap()).unwrap();
    let d = std::env::temp_dir().join(format!("arb-dexdex-uni-c-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let c = ctx(&d).await;
    for item in v["created"].as_array().unwrap() {
        let kind = item["kind"].as_str().unwrap();
        let src = universe_tail::Source {
            address: item["address"].as_str().unwrap().parse().unwrap(),
            topic: item["topic"].as_str().unwrap().parse::<B256>().unwrap(),
            v4: kind.contains("v4") || kind.contains("infinity"),
            family: arb::venues::bsc_dex::pools::families::make(kind, kind).unwrap(),
        };
        let logs: Vec<Log> = serde_json::from_value(item["logs"]["result"].clone()).unwrap();
        // Этап 2в: и особые виды (universe_special.rs — Balancer V3, Curve crypto и др.).
        let pools = universe_tail::resolve(&c, &[], std::slice::from_ref(&src), &logs).await;
        assert!(!logs.is_empty(), "{kind}: в записи нет событий");
        assert!(!pools.is_empty(), "{kind}: ни одного пула из {} событий", logs.len());
        assert!(pools.iter().all(|p| p.token0 < p.token1), "{kind}: пара не упорядочена");
        if src.v4 {
            assert!(pools.iter().all(|p| p.id.is_some()), "{kind}: синглтон без PoolId");
        }
    }
}
