//! Файл: tests/cycle_memo_668.rs
//! Что проверяет: решение 668 — когда память сигналов кругов (quote/cycle_uni_memo.rs) верна, на записи пулов BSC routes_2026-10-29:
//! - займ (решение 667): круг больше money.max_per_trade_usd, но не больше dex_dex.loan_max_usd берётся из памяти;
//! - сменились исполнитель, его версия или заёмщик кошелька — круги считаются заново, хотя пулы и настройки те же;
//! - база ушла с кошелька или вернулась — сигналы те же, что у прохода без памяти.
//!
//! Книга займа — записанный остаток USDT у Uniswap V4 (tests/data/flash_v1_bsc_live_2026-12-23_usd/lenders.json), один на все монеты.
//! Кто вызывает: cargo test (итог прохода общий на процесс — проходы идут одним тестом).
//! От чего зависит: tests/{route_common, calc_668_common}.

mod calc_668_common;
mod route_common;

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use arb::settings::accounts::ROW_DEX_DEX;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::cycle_scan_uni::UniSignal;
use calc_668_common::*;
use route_common::*;

const LENDERS: &str = "tests/data/flash_v1_bsc_live_2026-12-23_usd/lenders.json";
const OTHER: &str = "0x00000000000000000000000000000000000000ef";

/// Записанный кредитор Uniswap V4: адрес и ответ balanceOf.
fn recorded() -> (String, String) {
    let all: Value = serde_json::from_str(&std::fs::read_to_string(LENDERS).unwrap()).unwrap();
    let hit = all["books"].as_array().unwrap().iter().find(|b| b["lender"].as_str().unwrap().starts_with("uniswap_v4 "));
    let b = hit.expect("Uniswap V4 в записи");
    (b["lender"].as_str().unwrap().into(), b["balanceOf_holder"]["result"].as_str().unwrap().into())
}

/// Узел: на каждый вызов пачки — `answer`. Возвращает: адрес.
async fn node(answer: String) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let (mut got, mut buf) = (Vec::new(), vec![0u8; 64 * 1024]);
            let ask: Value = loop {
                let k = s.read(&mut buf).await.unwrap_or(0);
                got.extend_from_slice(&buf[..k]);
                let text = String::from_utf8_lossy(&got).to_string();
                match text.split("\r\n\r\n").nth(1).and_then(|b| serde_json::from_str(b).ok()) {
                    Some(v) => break v,
                    None if k == 0 => break Value::Null,
                    None => {}
                }
            };
            let one = |x: &Value| json!({"jsonrpc": "2.0", "id": x["id"], "result": answer});
            let body = ask.as_array().map_or_else(|| one(&ask), |all| all.iter().map(one).collect()).to_string();
            let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
            let r = format!("{head}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            let _ = s.write_all(r.as_bytes()).await;
        }
    });
    url
}

/// Рынок с кредитором записи: верх кругов за свои деньги и (если задан) займа, USD.
async fn lending(url: &str, lender: &str, own: u32, loan: Option<u32>) -> Parts {
    let p = market(&[103]).await;
    let (v, g) = (|| Scope::Venue("bsc_dex".into()), || Scope::Global);
    for (n, s, x) in [
        ("bsc.node_http_url", g(), Some(json!(url))),
        ("bsc.node_http_rps", g(), Some(json!(1_000))),
        ("http.timeout_ms", g(), Some(json!(60_000))),
        ("http.body_idle_ms", g(), Some(json!(60_000))),
        ("http.total_ms", g(), Some(json!(60_000))),
        ("http.max_body_bytes", g(), Some(json!(1_000_000))),
        ("dex_dex.universe_rps", v(), Some(json!(1_000))),
        ("dex_dex.lenders", v(), Some(json!([lender]))),
        ("money.max_per_trade_usd", v(), Some(json!(own))),
        ("dex_dex.loan_max_usd", v(), loan.map(|x| json!(x))),
    ] {
        p.ctx.settings.set(n, s, x, "тест").await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
    p
}

/// Вход займа заведомо дороже 10 USD.
fn big(s: &UniSignal) -> bool {
    let over = [(USDT, 10, 0), (WBNB, 1, 0), (CAKE, 100, 0), (BTCB, 1, 2)];
    s.flash.is_some() && over.iter().any(|(t, n, k)| s.sig.base == *t && s.sig.input > Decimal::new(*n, *k))
}

/// Базы на кошельках «DEX ↔ DEX» для следующего прохода (голова записи не меняется — второй раз не читаются).
async fn held(p: &Parts, bases: &[Address]) {
    p.universe().scan.lock().await.held = Some((0, Ok(Some(bases.iter().copied().collect()))));
}

async fn known(p: &Parts) -> u64 {
    pass(p, GWEI).await.1["known"].as_u64().expect("known")
}

#[tokio::test]
async fn memory_sees_loan_ceiling_wallets_and_bases() {
    // Займ: верх своих денег 10 USD, займа — миллион; для сравнения — миллион у обоих.
    let (lender, answer) = recorded();
    let url = node(answer).await;
    let p = lending(&url, &lender, 10, Some(1_000_000)).await;
    let (first, _) = pass(&p, GWEI).await;
    assert!(first.iter().any(big), "займов больше 10 USD нет");
    let (again, t) = pass(&p, GWEI).await;
    let wide = lending(&url, &lender, 1_000_000, None).await;
    known(&wide).await;
    assert!(t["known"].as_u64() >= Some(1), "{t}");
    assert_eq!(t["known"].as_u64(), Some(known(&wide).await), "крупные займы посчитаны заново: {t}");
    same("займ из памяти", &again, &first);

    // Кошелёк: пулы и настройки те же.
    let p = market(&[103]).await;
    known(&p).await;
    let all = known(&p).await;
    assert!(all >= 1);
    executor(&p, OTHER).await;
    assert_eq!((known(&p).await, known(&p).await), (0, all), "исполнитель");
    let acc = p.ctx.settings.accounts();
    let id = acc.wallets()[0].id.clone();
    acc.set_executor_version(&id, OTHER, Some("v2".into()), None, "тест").await.unwrap();
    assert_eq!((known(&p).await, known(&p).await), (0, all), "версия исполнителя");
    acc.add("w9", "займ", "wallet.test.w9", "bsc_dex:w9", "тест").await.unwrap();
    let row = acc.row_key(ROW_DEX_DEX, "bsc_dex").into_owned();
    acc.list_set(&row, vec!["w9".into()], "тест").await.unwrap();
    assert_eq!((known(&p).await, known(&p).await), (0, all), "список кошельков");
    acc.set_borrower("bsc_dex", "w9", Some(OTHER.into()), "тест").await.unwrap();
    assert_eq!((known(&p).await, known(&p).await), (0, all), "заёмщик");

    // Базы: было три, осталась USDT, вернулись.
    let (three, one) = ([USDT, WBNB, CAKE], [USDT]);
    let p = market(&[103]).await;
    held(&p, &three).await;
    let (before, _) = pass(&p, GWEI).await;
    held(&p, &one).await;
    let (left, _) = pass(&p, GWEI).await;
    let fresh = market(&[103]).await;
    held(&fresh, &one).await;
    let (full, _) = pass(&fresh, GWEI).await;
    assert!(left.iter().all(|s| s.sig.base == USDT), "сигнал с базой, которой на кошельке нет");
    same("база ушла", &left, &full);
    held(&p, &three).await;
    same("база вернулась", &pass(&p, GWEI).await.0, &before);
}
