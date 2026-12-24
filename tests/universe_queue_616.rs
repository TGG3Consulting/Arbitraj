//! Файл: tests/universe_queue_616.rs
//! Что делает: решение 616 (616-3 критики) — старые пулы, не оценённые предотбором, читаются из базы один раз на запуск
//! службы и ещё раз, только когда курс получил новый хаб; стоящие в очереди предотбора второй раз не ставятся
//! (pools/universe_queue.rs, universe_unrated.rs) — на записи обхода Camelot V4 (40 пулов).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, universe_npm_common}, arb::venues::bsc_dex::pools.

mod route_common;
mod universe_npm_common;

use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::timeout;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_store::UniPool;
use arb::venues::bsc_dex::pools::{universe_queue, universe_unrated};

use universe_npm_common::{LIMIT, USDC, WETH, chunk, walk};

/// 616-3: база перечитывается один раз на запуск; ещё раз — когда курс получил новый хаб, и то без стоящих в очереди.
#[tokio::test]
async fn database_is_read_once_until_hub_price_or_restart() {
    let (p, r, _, _) = universe_npm_common::stand(route_common::ctx().await).await;
    let venue = || Scope::Venue("bsc_dex".into());
    universe_npm_common::set(&p, "dex.settlement_contract", venue(), json!(USDC)).await;
    universe_npm_common::set(&p, "dex.native_wrapped", venue(), json!(WETH)).await;
    let (t, mut rx) = walk(&p);
    while timeout(LIMIT, rx.recv()).await.expect("срок").is_some() {}
    t.await.unwrap();

    let p = Parts::new(p.ctx.clone());
    let u = p.universe();
    let (tx, mut rx) = mpsc::channel(16);
    let (ctx, u2) = (p.ctx.clone(), u.clone());
    let run = tokio::spawn(async move { universe_unrated::run(&ctx, &u2, &tx, 10).await });
    let quiet = async |rx: &mut mpsc::Receiver<Vec<UniPool>>| timeout(Duration::from_millis(500), rx.recv()).await.is_err();
    assert!(quiet(&mut rx).await, "до первого прохода волн база не читается");
    // Все куски до пустого.
    let whole = async |rx: &mut mpsc::Receiver<Vec<UniPool>>| {
        let mut got = Vec::new();
        loop {
            match chunk(rx).await {
                x if x.is_empty() => return got,
                x => got.extend(x),
            }
        }
    };
    u.unrated.passed();
    let got = whole(&mut rx).await;
    assert_eq!(got.len() as u64, r["pools"].as_u64().unwrap());
    u.unrated.passed();
    assert!(quiet(&mut rx).await, "второй проход волн — база не перечитывается");

    // Пять пулов вышли из очереди неоценёнными (сверх предела памяти); обёртка натива получила курс.
    u.unrated.leave(&universe_queue::ids(&got[..5]), &[]);
    u.prices.anchor(WETH.parse().unwrap());
    u.unrated.passed();
    let more = whole(&mut rx).await;
    assert_eq!(more.len(), 5, "стоящие в очереди второй раз не ставятся");
    assert!(more.iter().all(|x| got[..5].contains(x)));
    run.abort();
}
