//! Файл: tests/v2_fee_router_560/replay.rs
//! Что делает: решение 560, условия (а)–(в) правила — доказательство комиссии (check/quoter_fee_batch.rs prove) через
//! проигрыватель записанных ответов узла. Локальный узел JSON-RPC по HTTP отвечает записанным ответом на тот же
//! eth_call (контракт, данные) и только на записанной метке блока 0x8519b4d; на иное — ошибкой «нет в записи»; на
//! пакет отвечает пакетом (приём tests/quoter_batch_verify/mod.rs; чтение тела запроса — общее, оттуда же). Ключ
//! записи берётся из поля data записи; бот шлёт те же байты в поле input.
//! Тесты: успех по трём парам на записанных суммах (три на сторону) — 0, 500 и 3000 долей 1e-6, узлу пришёл массив
//! из 7 вызовов; свежая запись с резервами соседней пары — «резервы пары в пакете не равны резервам сверки»; вход,
//! которого в записи нет (записанная сумма другой пары), — узел отвечает ошибкой, не доказано; «ответ первой сверки»
//! подан как записанный ответ другой суммы — «ответ роутера на сумму сверки в пакете не равен ответу первой сверки».
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod replay).
//! От чего зависит: arb::venues::bsc_dex::check::quoter_fee_batch, tests/quoter_batch_verify (body),
//! tests/v2_fee_router_560 (запись).
//! Настройки теста: узел — локальный проигрыватель (bsc.node_http_url), пределы HTTP; dex.router — роутер записи.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::U256;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::quoter_fee_batch::{
    FIRST, First, Inputs, NO_ROUTER, RESERVES, Unproven, prove,
};
use arb::venues::bsc_dex::ctx::Ctx;

use super::{Fix, Pair, ctx, entry, fee, fixture};

/// Размеры пакетов, пришедших узлу (число вызовов в массиве JSON-RPC).
type Sizes = Arc<Mutex<Vec<usize>>>;

/// Ответ на один вызов: записанный eth_call на записанной метке блока, иначе ошибка «нет в записи». Ошибок нет.
fn answer(rec: &HashMap<(String, String), String>, tag: &str, req: &Value) -> Value {
    let call = &req["params"][0];
    let key = (
        call["to"].as_str().unwrap_or_default().to_lowercase(),
        call["input"].as_str().unwrap_or_default().to_lowercase(),
    );
    let known = req["method"] == "eth_call" && req["params"][1] == tag;
    match rec.get(&key).filter(|_| known) {
        Some(r) => json!({"jsonrpc": "2.0", "id": req["id"], "result": r}),
        None => {
            json!({"jsonrpc": "2.0", "id": req["id"], "error": {"code": -32000, "message": "нет в записи"}})
        }
    }
}

/// Локальный узел с записанными ответами. Возвращает: адрес и размеры пришедших пакетов. Ошибок нет.
async fn node(f: &Fix) -> (String, Sizes) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let rec = Arc::new(f.calls.clone());
    let tag = format!("{:#x}", f.block);
    let sizes = Sizes::default();
    let out = sizes.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (rec, tag, sizes) = (rec.clone(), tag.clone(), sizes.clone());
            tokio::spawn(async move {
                let Some(b) = crate::quoter_batch_verify::body(&mut s).await else {
                    return;
                };
                let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
                let reply = match &v {
                    Value::Array(list) => {
                        sizes.lock().unwrap().push(list.len());
                        Value::Array(list.iter().map(|r| answer(&rec, &tag, r)).collect())
                    }
                    one => answer(&rec, &tag, one),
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

/// Окружение с проигрывателем вместо узла. Возвращает: окружение и размеры пришедших пакетов. Ошибок нет.
async fn wired(tag: &str, f: &Fix) -> (Ctx, Sizes) {
    let c = ctx(tag, f).await;
    let (url, sizes) = node(f).await;
    for (name, v) in [
        ("bsc.node_http_url", json!(url)),
        ("bsc.node_http_rps", json!(100000)),
        ("http.timeout_ms", json!(5000)),
        ("http.body_idle_ms", json!(5000)),
        ("http.total_ms", json!(10000)),
        ("http.max_body_bytes", json!(10_000_000)),
    ] {
        c.settings
            .set(name, Scope::Global, Some(v), "тест")
            .await
            .unwrap();
    }
    (c, sizes)
}

/// Записанные суммы стороны пары: `zero_in` — вход token0 («покупка» теста). Ошибок нет.
fn side(p: &Pair, zero_in: bool) -> Vec<U256> {
    p.quotes
        .iter()
        .filter(|q| (q.token_in == p.tokens[0]) == zero_in)
        .map(|q| q.amount)
        .collect()
}

/// Входы доказательства — записанные суммы пары, три на сторону. Ошибок нет.
fn inputs(p: &Pair) -> Inputs {
    Inputs {
        buy: side(p, true),
        sell: side(p, false),
    }
}

/// «Первая сверка»: записанная сумма `i` пары и ответ роутера на неё. Ошибок нет.
fn first(p: &Pair, i: usize) -> First {
    let q = &p.quotes[i];
    First {
        token_in: q.token_in,
        amount: q.amount,
        remote: q.out,
    }
}

#[tokio::test]
async fn recorded_node_proves_the_fee_of_each_pair_in_one_batch() {
    let f = fixture();
    let (c, sizes) = wired("v2fee560-replay", &f).await;
    for p in &f.pairs {
        sizes.lock().unwrap().clear();
        let e = entry(p, "v2_fork", f.block);
        let got = prove(&c, &e, f.block, &inputs(p), first(p, 0)).await;
        assert_eq!(got, Ok(fee(p)), "{}", p.name);
        // Узлу пришёл массив из 7 вызовов: getReserves и по три суммы на сторону (повтор запроса клиентом — тоже 7).
        let seen = sizes.lock().unwrap().clone();
        assert!(!seen.is_empty() && seen.iter().all(|n| *n == 7), "{seen:?}");
    }
}

#[tokio::test]
async fn recorded_node_refuses_what_is_not_proven() {
    let f = fixture();
    let (c, _) = wired("v2fee560-refuse", &f).await;
    let (a, b) = (&f.pairs[0], &f.pairs[1]);
    let e = entry(a, "v2_fork", f.block);
    // Свежая запись с резервами соседней пары — резервы пакета не те, с которыми шла сверка.
    let mut other = e.clone();
    other.pool.state = entry(b, "v2_fork", f.block).pool.state;
    let got = prove(&c, &other, f.block, &inputs(a), first(a, 0)).await;
    assert_eq!(got, Err(Unproven::words(RESERVES)));
    // Вход, которого в записи нет (записанная сумма другой пары), — узел отвечает ошибкой на этот вызов.
    let mut more = inputs(a);
    more.buy.push(b.quotes[0].amount);
    let err = prove(&c, &e, f.block, &more, first(a, 0)).await.unwrap_err();
    assert_eq!(err.why, NO_ROUTER);
    assert!(err.node.is_some_and(|t| t.contains("нет в записи")));
    // «Ответ первой сверки» — записанный ответ другой суммы: тот же вызов на том же блоке дал другое.
    let mut wrong = first(a, 0);
    wrong.remote = a.quotes[1].out;
    let got = prove(&c, &e, f.block, &inputs(a), wrong).await;
    assert_eq!(got, Err(Unproven::words(FIRST)));
    // Запись с другим блоком проигрыватель не отдаёт: узел не ответил на чтение резервов.
    let late = prove(&c, &e, f.block + 1, &inputs(a), first(a, 0)).await;
    assert!(late.is_err());
}
