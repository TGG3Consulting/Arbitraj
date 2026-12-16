//! Файл: tests/quoter_batch_verify/mod.rs (модуль набора tests/bsc_dex_quoter_261.rs — отдельный набор менял раскладку
//! частей CI, tests.yml: часть 0 с новым составом не укладывалась в память раннера)
//! Что делает: задача settle-base-verify — сверка с квотером пачкой (check/quoter_batch.rs, quoter_batch_rules.rs,
//! quoter_one.rs), своя доля очереди узла (node/queue.rs класс Verify), порядок прохода (check/quoter_order.rs ranks):
//! - замер числа обращений к узлу полного чтения пула на H (pools/load.rs refresh — прежний путь сверки) на ЗАПИСАННЫХ
//!   ответах узла BSC (блок 0x7b936ae, tests/data/indexers_2026-10-24/arb_node_responses_3_2026-10-25.json; пулы —
//!   tests/data/node_calls_3_2026-10-24.json: PancakeSwap V2/V3, Uniswap V3, Infinity CL, Uniswap V4). Узел — локальный
//!   JSON-RPC по HTTP (как tests/bsc_dex_review_t153.rs): на записанный eth_call — записанный ответ, на иное — ошибка;
//!   считает HTTP-запросы (кругов до узла) и вызовы JSON-RPC (места очереди node/pace.rs без Multicall3). Против этого —
//!   путь по памяти: на пачку одна голова и по одному eth_getLogs на группу фильтра (filters), на пул — только квотер;
//! - доказанные пулы (proven_by) на записанных логах узла BSC (tests/data/ws_logs_2026-10-26/responses.json: адрес,
//!   topics, blockNumber, logIndex кадра): событие после позиции памяти — не доказан; позиция памяти на нём или позже —
//!   доказан; отменённый реоргом — не в счёт;
//! - белый список (memory_kind): V2 с dex.v2_fee_source = fixed и V3 без fee() каждого чтения — да; V2 без настройки и
//!   Singleton без известного ключа (крючок не проверить) — нет;
//! - очередь: Verify ниже фона (строгий порядок), без доли поток фона не даёт Verify ни места, с долей 25 % — каждое
//!   четвёртое; при незаданной доле класс цикла — Background (pace::verify_class);
//! - ranks: пул курса промежуточной монеты — 0, самый глубокий пул пары — 1, прочие — 2.
//!
//! Квотер — 1 eth_call на сторону (check/quoter_compare.rs compare → quote/quoter.rs out_at), его ответов в записи нет —
//! в итоговой сумме это число берётся по коду.
//! Кто вызывает: tests/bsc_dex_quoter_261.rs (mod quoter_batch_verify).
//! От чего зависит: arb::venues::bsc_dex::{check::{quoter_batch, quoter_order}, node::{queue, pace}, pools::load},
//! tests/data.
//! Настройки: теста — значения записи (dex.tick_words = 2, TickLens, StateView; dex.multicall3 не задан).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;

use arb::core::types::PoolRef;
use arb::gateway::urgency::Urgency as Class;
use arb::settings::scope::Scope;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::bsc_dex::check::quoter_batch::{Hit, filters, memory_kind, proven_by};
use arb::venues::bsc_dex::check::quoter_order::{Row, ranks};
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::node::pace;
use arb::venues::bsc_dex::node::queue::{Pace, Shares};
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::pools::{families, load};
use arb::venues::bsc_dex::tokens::Tokens;

const REC: &str = "tests/data/indexers_2026-10-24/arb_node_responses_3_2026-10-25.json";
const POOLS: &str = "tests/data/node_calls_3_2026-10-24.json";
const WS: &str = "tests/data/ws_logs_2026-10-26/responses.json";
/// Блок записи (0x7b936ae).
const BLOCK: u64 = 0x7b936ae;
/// Вызовов квотера на пул: по одному на сторону (check/quoter_compare.rs).
const QUOTER: usize = 2;

/// Счётчики своего локального узла (у каждого теста свой узел — тесты идут одновременно): HTTP-запросы и вызовы JSON-RPC.
#[derive(Default)]
struct Count {
    posts: AtomicUsize,
    calls: AtomicUsize,
}

/// Окружение на настоящей SQLite без настроек (как tests/bsc_dex_review_t153.rs). Ошибок нет.
async fn ctx(tag: &str) -> Ctx {
    let d = std::env::temp_dir().join(format!("arb-batch-verify-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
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

/// Записанные eth_call: (контракт, данные) → результат. Ошибок нет.
fn recorded() -> HashMap<(String, String), String> {
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(REC).unwrap()).unwrap();
    doc["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["request"]["method"] == "eth_call")
        .map(|r| {
            let p = &r["request"]["params"][0];
            let key = (
                p["to"].as_str().unwrap().to_lowercase(),
                p["input"].as_str().unwrap().to_lowercase(),
            );
            (key, r["response"]["result"].as_str().unwrap().to_string())
        })
        .collect()
}

/// Ответ на один вызов: записанный eth_call или ошибка «нет в записи»; каждый вызов — в счётчик. Ошибок нет.
fn answer(rec: &HashMap<(String, String), String>, n: &Count, req: &Value) -> Value {
    n.calls.fetch_add(1, Ordering::SeqCst);
    let p = &req["params"][0];
    let to = p["to"].as_str().unwrap_or_default().to_lowercase();
    let data = p["input"]
        .as_str()
        .or(p["data"].as_str())
        .unwrap_or_default()
        .to_lowercase();
    match (req["method"].as_str(), rec.get(&(to, data))) {
        (Some("eth_call"), Some(r)) => json!({"jsonrpc": "2.0", "id": req["id"], "result": r}),
        _ => {
            json!({"jsonrpc": "2.0", "id": req["id"], "error": {"code": -32000, "message": "нет в записи"}})
        }
    }
}

/// Тело HTTP-запроса по content-length. Ошибок нет (обрыв — None). Общее с проигрывателем записи решения 560
/// (tests/v2_fee_router_560/replay.rs — модуль того же набора).
pub(crate) async fn body(s: &mut tokio::net::TcpStream) -> Option<Vec<u8>> {
    let (mut buf, mut chunk) = (Vec::new(), vec![0u8; 64 * 1024]);
    loop {
        let k = s.read(&mut chunk).await.unwrap_or(0);
        if k == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..k]);
        let text = String::from_utf8_lossy(&buf).to_string();
        let Some(at) = text.find("\r\n\r\n") else {
            continue;
        };
        let len = text[..at]
            .lines()
            .find_map(|h| {
                let (n, v) = h.split_once(':')?;
                n.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        if buf.len() >= at + 4 + len {
            return Some(buf[at + 4..at + 4 + len].to_vec());
        }
    }
}

/// Локальный узел с записанными ответами и своими счётчиками. Возвращает: адрес, счётчики. Ошибок нет.
async fn node() -> (String, Arc<Count>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let rec = Arc::new(recorded());
    let count = Arc::new(Count::default());
    let out = count.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (rec, n) = (rec.clone(), count.clone());
            tokio::spawn(async move {
                let Some(b) = body(&mut s).await else { return };
                n.posts.fetch_add(1, Ordering::SeqCst);
                let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
                let reply = match &v {
                    Value::Array(list) => {
                        Value::Array(list.iter().map(|r| answer(&rec, &n, r)).collect())
                    }
                    one => answer(&rec, &n, one),
                }
                .to_string();
                let r = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = s.write_all(r.as_bytes()).await;
            });
        }
    });
    (url, out)
}

/// Найденные пулы записи: (вид записи, найденный пул). Ошибок нет.
fn pools() -> Vec<(String, Found)> {
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(POOLS).unwrap()).unwrap();
    let cl: Address = "0xa0ffb9c1ce1fe56963b0321b32e7a0302114058b"
        .parse()
        .unwrap();
    let v4: Address = "0x28e2ea090877bf75740558f6bfb36a5ffee9e9df"
        .parse()
        .unwrap();
    doc["pools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let dex = p["tag"].as_str().unwrap().split(' ').nth(1).unwrap();
            let rec_kind = p["kind"].as_str().unwrap().to_string();
            let (kind, manager) = match rec_kind.as_str() {
                "v2" => ("pancakeswap_v2", None),
                "pcs_v3" => ("pancakeswap_v3", None),
                "uni_v3" => ("uniswap_v3", None),
                "infinity_cl" => ("pancakeswap_infinity_cl", Some(cl)),
                _ => ("uniswap_v4", Some(v4)),
            };
            let reference = match manager {
                None => PoolRef::Contract(p["addr"].as_str().unwrap().parse().unwrap()),
                Some(manager) => PoolRef::Singleton {
                    manager,
                    id: p["id"].as_str().unwrap().parse::<B256>().unwrap(),
                },
            };
            let sp = p["spacing"].as_i64().unwrap() as i32;
            let found = Found {
                family: families::make(dex, kind).unwrap(),
                reference,
                token0: Address::ZERO,
                token1: Address::ZERO,
                coin: Address::ZERO,
                fee_pips: None,
                tick_spacing: (sp > 0).then_some(sp),
                bin_step: None,
                key: None,
                hooks: None,
            };
            (rec_kind, found)
        })
        .collect()
}

/// Настройки записи. Принимает: окружение, адрес узла. Ошибок нет.
async fn configure(c: &Ctx, url: &str) {
    let (v, g) = (Scope::Venue("bsc_dex".into()), Scope::Global);
    let list = [
        ("bsc.node_http_url", g.clone(), json!(url)),
        ("bsc.node_http_rps", g.clone(), json!(100000)),
        ("http.timeout_ms", g.clone(), json!(5000)),
        ("http.body_idle_ms", g.clone(), json!(5000)),
        ("http.total_ms", g.clone(), json!(10000)),
        ("http.max_body_bytes", g, json!(10_000_000)),
        ("dex.tick_words", v, json!(2)),
        (
            "dex.tick_lens",
            Scope::Dex("pancakeswap-v3-bsc".into()),
            json!("0x9a489505a00cE272eAa5e07Dba6491314CaE3796"),
        ),
        (
            "dex.tick_lens",
            Scope::Dex("uniswap-bsc".into()),
            json!("0xD9270014D396281579760619CCf4c3af0501A47C"),
        ),
        (
            "dex.state_view",
            Scope::Dex("uniswap-v4-bsc".into()),
            json!("0xd13dd3d6e93f276fafc9db9e6bb47c1180aee0c4"),
        ),
    ];
    for (n, s, val) in list {
        c.settings.set(n, s, Some(val), "тест").await.unwrap();
    }
}

#[tokio::test]
async fn full_read_on_recorded_node_costs_more_than_memory_path() {
    let c = ctx("cost").await;
    let (url, n) = node().await;
    configure(&c, &url).await;
    let (tokens, reg) = (Tokens::default(), Registry::default());
    // Вид записи → (HTTP-запросов, вызовов) полного чтения каждого пула вида на H.
    let mut cost: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    let mut entries: Vec<(String, Entry)> = Vec::new();
    for (kind, f) in pools() {
        let e = load::entry(&c, &tokens, &reg, &f, "T", Address::ZERO, BLOCK)
            .await
            .unwrap();
        // Три замера, наименьший: путь чтения в коде один и тот же, а повтор запроса по обрыву соединения (локальный
        // узел закрывает соединение после ответа) может только добавить обращение.
        let mut best = (usize::MAX, usize::MAX);
        for _ in 0..3 {
            n.posts.store(0, Ordering::SeqCst);
            n.calls.store(0, Ordering::SeqCst);
            let fresh = load::refresh(&c, &tokens, &reg, &e, BLOCK).await.unwrap();
            assert_eq!(
                fresh.pool.state, e.pool.state,
                "{kind}: то же состояние на том же блоке"
            );
            let got = (
                n.posts.load(Ordering::SeqCst),
                n.calls.load(Ordering::SeqCst),
            );
            best = (best.0.min(got.0), best.1.min(got.1));
        }
        cost.entry(kind.clone()).or_default().push(best);
        entries.push((kind, e));
    }
    // Факт кода на записи: V2 — 1 круг (getReserves); V3 — 3 (slot0, liquidity, пачка 5 слов TickLens);
    // CL / V4 — 4 (slot0, liquidity, пачка слов битмапа, пачка тиков).
    let posts = |k: &str| cost[k].iter().map(|x| x.0).collect::<Vec<_>>();
    assert!(posts("v2").iter().all(|p| *p == 1), "{cost:?}");
    assert!(
        posts("pcs_v3")
            .iter()
            .chain(&posts("uni_v3"))
            .all(|p| *p == 3),
        "{cost:?}"
    );
    assert!(
        posts("infinity_cl")
            .iter()
            .chain(&posts("uni_v4"))
            .all(|p| *p == 4),
        "{cost:?}"
    );
    assert!(cost["pcs_v3"].iter().all(|x| x.1 == 2 + 5), "{cost:?}");
    // Белый список сверки по памяти: V3 — да; V2 — только с dex.v2_fee_source = fixed; Singleton без ключа — нет.
    let of = |k: &str| {
        entries
            .iter()
            .filter(|(x, _)| x == k)
            .map(|(_, e)| e)
            .collect::<Vec<_>>()
    };
    assert!(
        of("pcs_v3")
            .iter()
            .chain(&of("uni_v3"))
            .all(|e| memory_kind(&c, e))
    );
    assert!(
        of("v2").iter().all(|e| !memory_kind(&c, e)),
        "без dex.v2_fee_source — прежний путь"
    );
    let fixed = Some(json!("fixed"));
    c.settings
        .set(
            "dex.v2_fee_source",
            Scope::Dex("pancakeswap_v2".into()),
            fixed,
            "тест",
        )
        .await
        .unwrap();
    assert!(of("v2").iter().all(|e| memory_kind(&c, e)));
    assert!(
        of("infinity_cl")
            .iter()
            .chain(&of("uni_v4"))
            .all(|e| !memory_kind(&c, e))
    );
    // Пачка всех пулов записи: фильтров eth_getLogs — 1 (адреса V2/V3) + по менеджеру (CL, V4).
    let all: Vec<&Entry> = entries.iter().map(|(_, e)| e).collect();
    let groups = filters(&all).len();
    assert_eq!(groups, 3);
    let n = all.len() as f64;
    for (kind, list) in &cost {
        let full = list.iter().map(|x| x.0).max().unwrap();
        let before = 1 + full + QUOTER;
        let after = QUOTER as f64 + (1 + groups) as f64 / n;
        eprintln!(
            "{kind}: кругов до узла на пул — прежний путь {before}, по памяти в пачке из {n} — {after:.2}"
        );
        assert!(after < before as f64, "{kind}");
    }
}

/// Лог записи WS → Hit (адрес, topics[1], позиция, removed). Ошибок нет.
fn hit(f: &Value) -> Hit {
    let num =
        |k: &str| u64::from_str_radix(f[k].as_str().unwrap().trim_start_matches("0x"), 16).ok();
    Hit {
        address: f["address"].as_str().unwrap().parse().unwrap(),
        topic1: f["topics"]
            .get(1)
            .and_then(|t| t.as_str())
            .and_then(|t| t.parse().ok()),
        block: num("blockNumber"),
        index: num("logIndex"),
        removed: f["removed"].as_bool().unwrap_or(false),
    }
}

#[tokio::test]
async fn proven_only_without_logs_after_memory() {
    let c = ctx("proof").await;
    configure(&c, &node().await.0).await;
    let (tokens, reg) = (Tokens::default(), Registry::default());
    let (_, f) = pools().into_iter().find(|(k, _)| k == "v2").unwrap();
    let base = load::entry(&c, &tokens, &reg, &f, "T", Address::ZERO, BLOCK)
        .await
        .unwrap();
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(WS).unwrap()).unwrap();
    let frame = &rec["frames"][0];
    let h = hit(frame);
    let (b, i) = (h.block.unwrap(), h.index.unwrap());
    let at = |block: u64, log: Option<u64>| {
        let mut e = base.clone();
        e.pool.reference = PoolRef::Contract(h.address);
        e.synced_block = block;
        e.synced_log = log;
        e
    };
    let (before, on, after_whole, earlier_log) = (
        at(b - 1, None),
        at(b, Some(i)),
        at(b, None),
        at(b, Some(i - 1)),
    );
    for (e, want) in [
        (&before, false),
        (&on, true),
        (&after_whole, true),
        (&earlier_log, false),
    ] {
        let one = proven_by(&[e], std::slice::from_ref(&h));
        assert_eq!(
            one.contains_key(&e.pool.reference),
            want,
            "память {} {:?}",
            e.synced_block,
            e.synced_log
        );
    }
    // Отменённый реоргом лог — не в счёт; лог другого адреса — не этого пула.
    let mut gone = h.clone();
    gone.removed = true;
    assert!(proven_by(&[&before], &[gone]).contains_key(&before.pool.reference));
    let mut other = h.clone();
    other.address = Address::ZERO;
    assert!(proven_by(&[&before], &[other]).contains_key(&before.pool.reference));
}

/// Поток фона (12 мест) и 4 ждущих Verify: сколько мест Verify среди первых 12 отданных при доле `verify` %.
async fn verify_slots(verify: f64) -> usize {
    let pace = Pace::default();
    let step = Duration::from_millis(5);
    let sh = Shares {
        background: 0.0,
        verify,
        grace: None,
    };
    pace.take_shares(Class::Background, step, sh).await;
    let done = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = vec![];
    for (class, n) in [(Class::Verify, 4), (Class::Background, 12)] {
        for _ in 0..n {
            let (pace, done) = (pace.clone(), done.clone());
            tasks.push(tokio::spawn(async move {
                pace.take_shares(class, step, sh).await;
                done.lock().unwrap().push(class);
            }));
        }
    }
    for t in tasks {
        t.await.unwrap();
    }
    let order = done.lock().unwrap().clone();
    order[..12].iter().filter(|c| **c == Class::Verify).count()
}

#[tokio::test]
async fn verify_is_below_background_and_gets_its_share() {
    assert_eq!(verify_slots(0.0).await, 0, "без доли — после всего фона");
    assert_eq!(
        verify_slots(25.0).await,
        3,
        "доля 25 % — каждое четвёртое место"
    );
    let c = ctx("class").await;
    assert_eq!(
        pace::verify_class(&c),
        Class::Background,
        "доля не задана — как раньше"
    );
    c.settings
        .set(pace::VERIFY_SHARE, Scope::Global, Some(json!(30)), "тест")
        .await
        .unwrap();
    assert_eq!(pace::verify_class(&c), Class::Verify);
}

#[test]
fn rate_pools_first_then_top_pool_of_each_pair() {
    let a = |n: u8| Address::repeat_byte(n);
    let (usdc, weth, x) = (a(1), a(2), a(3));
    let row = |coin, counter, d: i64| Row {
        coin,
        counter,
        depth: Decimal::from(d),
        done: false,
    };
    let rows = [
        row(x, weth, 50),   // самый глубокий X–WETH
        row(x, weth, 10),   // второй X–WETH
        row(weth, usdc, 5), // пул курса WETH–USDC (мелкий — всё равно первым)
        row(x, usdc, 1),    // единственный X–USDC
        row(weth, usdc, 900),
    ];
    assert_eq!(ranks(&rows, Some(usdc)), vec![1, 2, 0, 1, 0]);
}
