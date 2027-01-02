//! Файл: tests/multicur_left_wallet_770.rs
//! Что делает: решение 770, П7.3, часть 3.2 — чтение кошелька DEX «уходил ли токен после записи обмена и может ли обмен ещё войти» (wallet/left.rs) против локального узла: настоящие запросы eth_*,
//! ответы узла составлены по execution-apis. Проверяет границу поиска снизу, нулевые переводы, замещение с другим хешем, чужую транзакцию, неподтверждённые отправки и узел без старых блоков.
//! От чего зависит: arb::venues::bsc_dex, tests/route_common, axum. Моков бота нет.

mod route_common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use alloy_primitives::{Address, B256, U256, keccak256};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::left_wallet::{LeftAsk, LeftWallet};
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::wallet::{left, signer};
use axum::{Json, Router, extract::State, routing::post};
use chrono::{DateTime, TimeDelta, Utc};
use route_common::{BTCB, CAKE};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;

const HEAD: u64 = 24_000_000;
/// Секунд между блоками узла.
const STEP: u64 = 3;
const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
/// Nonce обмена и глубина, на которой занятый nonce окончателен.
const NONCE: u64 = 7;
const DEEP: u64 = 3;

struct Moved {
    block: u64,
    token: Address,
    from: Address,
    to: Address,
    units: U256,
    tx: B256,
}

/// Что знает узел.
struct Chain {
    /// Время головы, секунды Unix.
    now: i64,
    moved: Vec<Moved>,
    /// Nonce следующей транзакции кошелька: в голове, на глубине DEEP, с неподтверждёнными.
    latest: u64,
    deep: u64,
    pending: u64,
    /// Отправитель и nonce транзакций по хешу.
    nonces: Vec<(B256, Address, u64)>,
    /// Головы следующих ответов; кончились — HEAD: запрос ушёл на резервный узел, а он отстал.
    heads: VecDeque<u64>,
    /// Логов раньше этого блока узел не отдаёт.
    logs_from: u64,
    /// Самих блоков раньше этого нет.
    blocks_from: u64,
    /// Запросы по порядку: метод и параметры.
    asked: Vec<(String, Value)>,
}

type Node = Arc<Mutex<Chain>>;

fn number(v: &Value) -> u64 {
    u64::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

fn topic(a: Address) -> B256 {
    B256::left_padding_from(a.as_slice())
}

fn answer(c: &mut Chain, q: &Value) -> Value {
    let (method, p) = (q["method"].as_str().unwrap().to_string(), q["params"].clone());
    c.asked.push((method.clone(), p.clone()));
    let bad = |text: &str| json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": -32000, "message": text}});
    let result = match method.as_str() {
        "eth_blockNumber" => json!(format!("{:#x}", c.heads.pop_front().unwrap_or(HEAD))),
        "eth_getBlockByNumber" => {
            let n = number(&p[0]);
            if n > HEAD || n < c.blocks_from { Value::Null } else { json!({"number": p[0], "timestamp": format!("{:#x}", c.now as u64 - (HEAD - n) * STEP)}) }
        }
        "eth_getTransactionCount" => json!(format!(
            "{:#x}",
            match p[1].as_str().unwrap() {
                "latest" => c.latest,
                "pending" => c.pending,
                _ if number(&p[1]) <= HEAD - DEEP => c.deep,
                _ => c.latest,
            }
        )),
        "eth_getTransactionByHash" => c.nonces.iter().find(|x| json!(x.0) == p[0]).map_or(Value::Null, |(h, from, n)| json!({"hash": h, "from": from, "nonce": format!("{n:#x}")})),
        "eth_getLogs" => {
            assert_eq!(p[0]["toBlock"], "latest");
            let (from, to) = (number(&p[0]["fromBlock"]), HEAD);
            if from < c.logs_from {
                return bad("узел теста: таких старых логов нет");
            }
            let mine = |m: &&Moved| (from..=to).contains(&m.block) && json!(m.token) == p[0]["address"] && json!(topic(m.from)) == p[0]["topics"][1];
            let log = |(i, m): (usize, &Moved)| {
                json!({"address": m.token, "topics": [keccak256("Transfer(address,address,uint256)"), topic(m.from), topic(m.to)], "data": B256::from(m.units),
                    "blockNumber": format!("{:#x}", m.block), "blockHash": B256::repeat_byte(1), "transactionHash": m.tx, "transactionIndex": "0x1", "logIndex": format!("{i:#x}"), "removed": false})
            };
            Value::Array(c.moved.iter().filter(mine).enumerate().map(log).collect())
        }
        m => return bad(&format!("узел теста: {m}")),
    };
    json!({"jsonrpc": "2.0", "id": q["id"], "result": result})
}

async fn serve(State(n): State<Node>, Json(body): Json<Value>) -> Json<Value> {
    let mut c = n.lock().unwrap();
    Json(match body {
        Value::Array(all) => all.iter().map(|q| answer(&mut c, q)).collect(),
        q => answer(&mut c, &q),
    })
}

/// Площадка с кошельком и узел: у кошелька вошли транзакции до NONCE, уходов нет.
async fn shop() -> (Parts, Node, Address) {
    let mut p = route_common::parts().await;
    let now = Utc::now().timestamp();
    let node = Arc::new(Mutex::new(Chain { now, moved: vec![], latest: NONCE, deep: NONCE, pending: NONCE, nonces: vec![], heads: VecDeque::new(), logs_from: 0, blocks_from: 0, asked: vec![] }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/", post(serve)).with_state(node.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    for (k, v) in [
        ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(100_000)), ("http.timeout_ms", json!(5000)), ("http.body_idle_ms", json!(5000)),
        ("http.total_ms", json!(5000)), ("http.max_body_bytes", json!(1_000_000)),
    ] {
        p.ctx.settings.set(k, Scope::Global, Some(v), "тест").await.unwrap();
    }
    for (k, v) in [("dex.evm_chain_id", json!(56)), ("dex.chain", json!("bsc")), ("feed.stale_after_ms", json!(600_000)), ("feed.max_block_age_ms", json!(600_000)), ("send.replaced_confirm_blocks", json!(DEEP))] {
        p.ctx.settings.set(k, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    let pw = || Zeroizing::new("pw".to_string());
    p.ctx.vault.create(pw(), KDF).await.unwrap();
    // Ключ из примера EIP-155 (https://eips.ethereum.org/EIPS/eip-155).
    p.ctx.vault.change(pw(), "wallet.w1.key", Some(Zeroizing::new("46".repeat(32))), KDF).await.unwrap();
    p.ctx.settings.accounts().add("w1", "w1", "wallet.w1.key", "bsc_dex:w1", "тест").await.unwrap();
    p.ctx = p.ctx.with_account("w1");
    p.heads.remember_time(HEAD, BlockTime { secs: now as u64, millis: now as u64 * 1000 });
    p.heads.observe(HEAD);
    let wallet = signer::address(&p.ctx).unwrap();
    (p, node, wallet)
}

fn e18(n: u64) -> U256 {
    U256::from(n) * U256::from(10).pow(U256::from(18))
}

fn hash(n: u8) -> B256 {
    B256::repeat_byte(n)
}

/// Уход BTCB с кошелька за `ago` блоков до головы.
fn gone(wallet: Address, ago: u64, units: U256, tx: B256) -> Moved {
    Moved { block: HEAD - ago, token: BTCB, from: wallet, to: Address::repeat_byte(0xaa), units, tx }
}

/// Обмен записан `blocks` блоков назад.
fn ask(blocks: u64, tx: Option<(B256, u64)>) -> LeftAsk {
    LeftAsk { since: Utc::now() - TimeDelta::seconds((blocks * STEP) as i64), after: None, give: Decimal::TWO, tx: tx.map(|(h, n)| (h.to_string(), n)) }
}

async fn look(p: &Parts, ask: &LeftAsk) -> Result<LeftWallet, GatewayError> {
    left::left(p, BTCB, ask).await
}

/// С какого блока до головы спросили логи в первый раз.
fn since(n: &Node) -> u64 {
    let c = n.lock().unwrap();
    let (_, p) = c.asked.iter().find(|(m, _)| m == "eth_getLogs").expect("логи не спрошены");
    number(&p[0]["fromBlock"])
}

/// Уходов нет, неподтверждённых отправок нет: обмена не было. Смотрят от записи обмена до головы узла.
#[tokio::test]
async fn nothing_left_and_nothing_to_wait_for() {
    let (p, node, _) = shop().await;
    assert_eq!(look(&p, &ask(100, None)).await.unwrap(), LeftWallet::default());
    let from = since(&node);
    // Блок записи или чуть раньше: расхождение часов — секунды, не сотни блоков.
    assert!((HEAD - 110..=HEAD - 100).contains(&from), "с блока {from}");
}

/// Уход до записи обмена — не он; уход после — виден, с суммой, временем и блоком. Две записи одной транзакции — одна сумма.
#[tokio::test]
async fn only_what_left_after_the_record_counts() {
    let (p, node, w) = shop().await;
    let now = {
        let mut c = node.lock().unwrap();
        c.moved = vec![gone(w, 500, e18(9), hash(1)), gone(w, 50, e18(2), hash(2)), gone(w, 50, e18(3), hash(2)), gone(w, 10, e18(4), hash(3))];
        c.now
    };
    let got = look(&p, &ask(100, None)).await.unwrap();
    let all: Vec<(String, Decimal, u64)> = got.gone.iter().map(|x| (x.tx.clone(), x.sum, x.block)).collect();
    assert_eq!(all, [(hash(2).to_string(), Decimal::from(5), HEAD - 50), (hash(3).to_string(), Decimal::from(4), HEAD - 10)]);
    assert_eq!(got.gone[0].at, DateTime::from_timestamp(now - (50 * STEP) as i64, 0));
    assert!(got.gone.iter().all(|x| !x.same_nonce), "хеша обмена нет — сравнивать не с чем");
}

/// Перевод нуля с кошелька может записать кто угодно, перевод самому себе денег не уносит, другой токен — не наш вопрос.
#[tokio::test]
async fn zero_own_and_foreign_transfers_are_not_leaving() {
    let (p, node, w) = shop().await;
    let other = Moved { token: CAKE, ..gone(w, 20, e18(1), hash(4)) };
    let own = Moved { to: w, ..gone(w, 20, e18(1), hash(5)) };
    node.lock().unwrap().moved = vec![gone(w, 20, U256::ZERO, hash(6)), own, other];
    assert_eq!(look(&p, &ask(100, None)).await.unwrap().gone, []);
}

/// Прошлый обмен этих денег уже в учёте: смотрят со следующего блока, хотя часы показали бы раньше.
#[tokio::test]
async fn the_previous_exchange_is_not_seen_again() {
    let (p, node, w) = shop().await;
    node.lock().unwrap().moved = vec![gone(w, 90, e18(2), hash(1)), gone(w, 89, e18(3), hash(2))];
    let got = look(&p, &LeftAsk { after: Some(HEAD - 90), ..ask(100, None) }).await.unwrap();
    assert_eq!(got.gone.iter().map(|x| x.tx.clone()).collect::<Vec<_>>(), [hash(2).to_string()]);
    assert_eq!(since(&node), HEAD - 89);
}

/// Обмен отдавал 2 BTCB и замещён: его nonce занят транзакцией с другим хешем. «Тот же nonce» — только если отправил её этот же кошелёк: у чужого вызова, который увёл токен по разрешению, номер мог совпасть
/// случайно. Сумма — отдельно: ушло ровно столько же (хотя бы и двумя переводами одной транзакции) или другая.
#[tokio::test]
async fn a_replacement_with_another_hash_is_pointed_at() {
    let (p, node, w) = shop().await;
    {
        let mut c = node.lock().unwrap();
        c.moved = vec![gone(w, 30, e18(1), hash(2)), gone(w, 30, e18(1), hash(2)), gone(w, 25, e18(3), hash(3)), gone(w, 20, e18(2), hash(4)), gone(w, 15, e18(2), hash(5))];
        c.nonces = vec![(hash(2), w, NONCE), (hash(3), w, NONCE), (hash(4), Address::repeat_byte(0xbb), NONCE), (hash(5), w, NONCE + 1)];
        (c.latest, c.deep, c.pending) = (NONCE + 2, NONCE + 2, NONCE + 2);
    }
    let got = look(&p, &ask(100, Some((hash(1), NONCE)))).await.unwrap();
    assert_eq!(got.gone.iter().map(|x| (x.same_nonce, x.whole)).collect::<Vec<_>>(), [(true, true), (true, false), (false, true), (false, true)]);
    assert_eq!(got.open, None);
}

/// Основной узел ответил о nonce и упал, а резервный отстал: его голова ниже. Ни «уходов нет», ни «старых блоков нет» — спросить позже. Отстать он мог и перед самими логами.
#[tokio::test]
async fn a_node_that_fell_behind_is_asked_later() {
    let (p, node, _) = shop().await;
    for heads in [vec![HEAD, HEAD - 1], vec![HEAD, HEAD, HEAD - 1]] {
        node.lock().unwrap().heads = heads.clone().into();
        let e = look(&p, &ask(100, None)).await.unwrap_err();
        assert!(e.code == ErrorCode::StaleData && e.message.contains("узел отстал"), "{heads:?}: {}", e.message);
        assert!(node.lock().unwrap().heads.is_empty(), "{heads:?}");
    }
    look(&p, &ask(100, None)).await.unwrap();
}

/// Nonce обмена занял чужой вывод, токен не уходил: обмена не было.
#[tokio::test]
async fn a_foreign_transaction_on_the_nonce_means_no_exchange() {
    let (p, node, _) = shop().await;
    {
        let mut c = node.lock().unwrap();
        (c.latest, c.deep, c.pending) = (NONCE + 1, NONCE + 1, NONCE + 1);
    }
    assert_eq!(look(&p, &ask(100, Some((hash(1), NONCE)))).await.unwrap(), LeftWallet::default());
}

/// Nonce свободен или занят только что (глубины ещё нет): обмен может войти.
#[tokio::test]
async fn a_free_or_fresh_nonce_keeps_the_exchange_open() {
    let (p, node, _) = shop().await;
    for latest in [NONCE, NONCE + 1] {
        {
            let mut c = node.lock().unwrap();
            (c.latest, c.pending) = (latest, latest);
        }
        let open = look(&p, &ask(100, Some((hash(1), NONCE)))).await.unwrap().open;
        assert!(open.as_deref().is_some_and(|t| t.contains("nonce 7")), "в голове {latest}: {open:?}");
    }
}

/// Хеш неизвестен, а у кошелька есть отправленное и не вошедшее: это может быть обмен.
#[tokio::test]
async fn pending_transactions_keep_an_unknown_exchange_open() {
    let (p, node, _) = shop().await;
    node.lock().unwrap().pending = NONCE + 1;
    let open = look(&p, &ask(100, None)).await.unwrap().open;
    assert!(open.as_deref().is_some_and(|t| t.contains("не вошли: 1")), "{open:?}");
}

/// Транзакция, вошедшая между чтениями, не теряется: nonce читают раньше головы, а голову — раньше логов.
#[tokio::test]
async fn the_nonce_is_read_before_the_head_and_the_logs() {
    let (p, node, _) = shop().await;
    look(&p, &ask(100, None)).await.unwrap();
    let c = node.lock().unwrap();
    let at = |m: &str| c.asked.iter().position(|(x, _)| x == m).unwrap();
    let last = c.asked.iter().rposition(|(x, _)| x == "eth_getTransactionCount").unwrap();
    assert!(last < at("eth_blockNumber") && at("eth_blockNumber") < at("eth_getLogs"), "{:?}", c.asked.iter().map(|x| &x.0).collect::<Vec<_>>());
}

/// Узел не хранит нужных логов или самих блоков: доказать нечем — не сбой и не «уходов нет».
#[tokio::test]
async fn a_node_without_old_blocks_proves_nothing() {
    let (p, node, _) = shop().await;
    node.lock().unwrap().logs_from = HEAD - 50;
    assert_eq!(look(&p, &ask(100, None)).await.unwrap_err().code, ErrorCode::NotApplicable);
    {
        let mut c = node.lock().unwrap();
        (c.logs_from, c.blocks_from) = (0, HEAD - 50);
    }
    assert_eq!(look(&p, &ask(100, None)).await.unwrap_err().code, ErrorCode::NotApplicable);
}

/// Старых блоков или логов нет, а обмен ещё может войти: ответ — второе, не «доказать нечем». Хеш неизвестен или известен — одинаково.
#[tokio::test]
async fn an_open_exchange_is_told_by_a_node_without_old_blocks() {
    let (p, node, _) = shop().await;
    for (logs, blocks) in [(HEAD - 50, 0), (0, HEAD - 50)] {
        {
            let mut c = node.lock().unwrap();
            (c.logs_from, c.blocks_from, c.pending) = (logs, blocks, NONCE + 1);
        }
        for tx in [None, Some((hash(1), NONCE))] {
            let got = look(&p, &ask(100, tx)).await.unwrap();
            assert!(got.gone.is_empty() && got.open.is_some(), "{got:?}");
        }
    }
}

/// Голова узла ещё не выше блока прошлого обмена: смотреть негде, но это «позже», а не «узел не помнит».
#[tokio::test]
async fn a_head_behind_the_previous_exchange_is_waited_for() {
    let (p, node, _) = shop().await;
    for after in [HEAD, HEAD + 5] {
        let e = look(&p, &LeftAsk { after: Some(after), ..ask(100, None) }).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::StaleData, "{}", e.message);
    }
    assert!(!node.lock().unwrap().asked.iter().any(|(m, _)| m == "eth_getLogs"));
    look(&p, &LeftAsk { after: Some(HEAD - 1), ..ask(100, None) }).await.unwrap();
}

/// Логов узел не отдаёт совсем: сбой, спросить позже.
#[tokio::test]
async fn a_node_without_any_logs_is_a_failure() {
    let (p, node, _) = shop().await;
    node.lock().unwrap().logs_from = HEAD + 1;
    let e = look(&p, &ask(100, None)).await.unwrap_err();
    assert_ne!(e.code, ErrorCode::NotApplicable, "{}", e.message);
}
