//! Файл: tests/bsc_dex_quote_kept_630.rs
//! Что делает: решение 630 — узел отвечает медленнее срока расчёта (profit.calc_timeout_ms): первый расчёт котировки
//! маршрута брошен, место счёта свободно сразу, но чтение, итог которого ложится в общий кэш, доходит до кэша
//! (node/kept_read.rs). Второй расчёт ждёт то же чтение и проходит; запрос к узлу — один. Без этого кэш при медленном
//! узле не наполнялся бы никогда и монета перестала бы считаться.
//! (1) кэш без своего замка (once): decimals токена; брошены два расчёта подряд, проходит третий;
//! (2) кэш со своим замком (kept): цена газа eth_gasPrice.
//! Данные: ответ decimals() USDT BSC — tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json; цена газа — из
//! tests/data/bsc_queue_incident_2026-12-04/txs.jsonl (140 492 800 wei). Узел — локальный: отвечает по звонку теста.
//! Места — общий статик процесса: отдельный бинарник, проверки по очереди в одном тесте. Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::quote::{abandon, cpu}, arb::gateway::cpu_budget, tests/route_common.

mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use alloy_primitives::{Address, U256, address};
use chrono::Utc;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use arb::gateway::cpu_budget;
use arb::gateway::errors::GatewayResult;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::{Quoting, abandon, cpu};

const RAW_RPC: &str = "tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json";
/// USDT BSC — токен записанного ответа decimals().
const TOKEN: Address = address!("0x55d398326f99059ff775485246999027b3197955");
/// Цена газа записи, wei.
const GAS: u64 = 140_492_800;
/// Срок расчёта: короче ответа узла (узел молчит, пока тест не позвонит).
const CALC: Duration = Duration::from_millis(300);
/// Срок, за который обязано случиться всё остальное.
const SOON: Duration = Duration::from_secs(10);

/// Узел: число запросов и разрешения на ответ (одно — на один ответ).
struct Node {
    asked: Arc<AtomicUsize>,
    answer: Arc<Semaphore>,
}

/// Записанный ответ decimals() токена TOKEN. Ошибок нет (паника — записи нет).
fn recorded_decimals() -> Value {
    let all: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(RAW_RPC).unwrap()).unwrap();
    let hit = |e: &&Value| {
        let to = e["params"][0]["to"].as_str().and_then(|t| t.parse::<Address>().ok());
        to == Some(TOKEN) && e["params"][0]["input"] == json!("0x313ce567")
    };
    all.iter().find(hit).expect("запись decimals()")["result"].clone()
}

/// Локальный узел, настройки узла и одно место счёта на весь бот.
async fn node(p: &Parts) -> Node {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let n = Node { asked: Arc::default(), answer: Arc::new(Semaphore::new(0)) };
    let (asked, answer) = (n.asked.clone(), n.answer.clone());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (asked, answer) = (asked.clone(), answer.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let k = s.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..k]).to_string();
                let v: Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null);
                asked.fetch_add(1, Ordering::AcqRel);
                answer.acquire().await.unwrap().forget();
                let result = match v["method"].as_str() {
                    Some("eth_gasPrice") => json!(format!("{GAS:#x}")),
                    _ => recorded_decimals(),
                };
                let reply = json!({"jsonrpc": "2.0", "id": v["id"], "result": result}).to_string();
                let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
                let r = format!("{head}\r\ncontent-length: {}\r\n\r\n{reply}", reply.len());
                let _ = s.write_all(r.as_bytes()).await;
            });
        }
    });
    let v = || Scope::Venue("bsc_dex".into());
    for (k, s, val) in [
        ("bsc.node_http_url", Scope::Global, json!(url)),
        ("bsc.node_http_rps", Scope::Global, json!(100)),
        ("http.timeout_ms", Scope::Global, json!(600_000)),
        ("http.body_idle_ms", Scope::Global, json!(600_000)),
        ("http.total_ms", Scope::Global, json!(600_000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("cpu.threads_max", Scope::Global, json!(1)),
        ("dex.gas_mode", v(), json!("legacy")),
        ("send.gas_price_markup_pct", v(), json!("0")),
        ("feed.stale_after_ms", v(), json!(600_000)),
        ("feed.max_block_age_ms", v(), json!(600_000)),
    ] {
        p.ctx.settings.set(k, s, Some(val), "тест").await.unwrap();
    }
    n
}

/// Прерываемый расчёт, как у котировки маршрута (quote/market_selection.rs). `read` — что он спрашивает у узла.
async fn calc<T, F>(q: &Quoting, read: F) -> GatewayResult<T>
where
    T: Send + 'static,
    F: Future<Output = GatewayResult<T>> + Send + 'static,
{
    let (_lost, work) = abandon::cancellable(q.ctx.clone(), Box::pin(read));
    cpu::run(&q.ctx, Box::pin(work)).await
}

/// Расчёт брошен по сроку CALC, место счёта свободно, хотя узел ещё молчит.
async fn dropped<T, F>(q: &Quoting, read: F, case: &str)
where
    T: Send + 'static,
    F: Future<Output = GatewayResult<T>> + Send + 'static,
{
    assert!(tokio::time::timeout(CALC, calc(q, read)).await.is_err(), "{case}: узел ответил раньше срока");
    let free = async {
        while cpu_budget::used() != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(SOON, free).await.unwrap_or_else(|_| panic!("{case}: место не отдано"));
}

/// Обе проверки (см. шапку). Паника — тест.
async fn slow_node() {
    let p = route_common::parts().await;
    let n = node(&p).await;
    let q = p.quoting();
    let asked = || n.asked.load(Ordering::Acquire);

    // (1) decimals.
    let decimals = || {
        let q = q.clone();
        async move { q.tokens.decimals(&q.ctx, TOKEN).await }
    };
    dropped(&q, decimals(), "decimals, первый").await;
    dropped(&q, decimals(), "decimals, второй").await;
    assert_eq!(asked(), 1, "второй расчёт послал свой запрос");
    n.answer.add_permits(1);
    let got = tokio::time::timeout(SOON, calc(&q, decimals())).await.expect("третий расчёт не дождался");
    assert_eq!(got.expect("decimals"), 18);
    assert_eq!(asked(), 1, "decimals: запрос к узлу не один");

    // (2) цена газа: голова одна и та же, цены в памяти ещё нет.
    let now = u64::try_from(Utc::now().timestamp_millis()).unwrap();
    q.heads.observe(100);
    q.heads.remember_time(100, BlockTime { secs: now / 1000, millis: now });
    let gas = || {
        let q = q.clone();
        async move { q.gas.wei(&q.ctx, &q.heads).await }
    };
    dropped(&q, gas(), "газ, первый").await;
    dropped(&q, gas(), "газ, второй").await;
    assert_eq!(asked(), 2, "газ: второй расчёт послал свой запрос");
    n.answer.add_permits(1);
    let got = tokio::time::timeout(SOON, calc(&q, gas())).await.expect("газ: третий расчёт не дождался");
    assert_eq!(got.expect("цена газа"), U256::from(GAS));
    assert_eq!(asked(), 2, "газ: запрос к узлу не один");
}

/// Свой рантайм, закрытый без ожидания потоков счёта: повисший счёт — упавший тест, а не повисший прогон.
#[test]
fn reads_for_cache_outlive_abandoned_calc() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let done = rt.block_on(async { tokio::spawn(slow_node()).await });
    rt.shutdown_background();
    done.expect("медленный узел");
}
