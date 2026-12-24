//! Файл: tests/nocex_579_heads_record.rs
//! Что делает: решение 579 — Площадка Ethereum на записанных ответах узла (tests/data/nocex_579_heads_2026-12-24):
//! - Т1а: в П голова Площадки проходит запись по порядку до последнего блока, повтор номера новой головы не даёт, время
//!   блока — из записи; кроме номера, блока и chainId, узел не спрашивают;
//! - Т2: П → Р → П с удачной подпиской на рынок (pools/market.rs спрашивает узел): передача и возврат — по одной записи в
//!   журнале, задач Площадки в Р нет, в П они новые, голова в каждом режиме растёт дальше и опрашивается одна.
//!
//! Чего здесь нет: монет рынка (список — только USDT, пулов в подписке нет) и темпа живой сети — узел отдаёт следующий
//! номер, пока тест разрешает (`allow`), дальше повторяет последний.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/nocex_579_heads_common (узел записи), arb::venues::bsc_dex::{parts, resubscribe}.

mod nocex_579_heads_common;
mod route_common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use arb::core::types::Asset;
use arb::gateway::events::MarketEvent;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::resubscribe::Subs;
use arb::venues::bsc_dex::resubscribe::place::{Mode, Note, text};

use nocex_579_heads_common::{Node, POLL_MS, hex, start};

/// Ждёт, пока `ok` не станет верным (до 10 с). Ошибок нет (паника теста).
async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("не дождались: {what}");
}

fn head(p: &Parts) -> u64 {
    p.heads.latest().map_or(0, |h| h.number)
}

/// Записей журнала о переходе `n`.
async fn notes(p: &Parts, n: Note) -> usize {
    let all = p.ctx.journal.list(1000, None).await.unwrap();
    let same = all.iter().filter(|e| e.kind == "venue.heads" && e.message == text(n));
    same.map(|e| e.repeats.unwrap_or(1) as usize).sum()
}

#[tokio::test]
async fn t1a_place_head_follows_the_record() {
    let (node, p) = start().await;
    let nums = node.numbers();
    let (mut rx, last) = (p.heads.watch(), *nums.last().unwrap());
    node.allow(nums.len());
    let (tx, _core) = mpsc::channel::<MarketEvent>(4096);
    let subs = Subs::default();
    subs.attach_place(&p, tx, true).await.unwrap();
    assert_eq!(subs.place().mode(), Mode::P);
    let mut seen: Vec<u64> = Vec::new();
    while seen.last() != Some(&last) {
        tokio::time::timeout(Duration::from_secs(10), rx.changed()).await.expect("голова встала").unwrap();
        seen.extend(rx.borrow_and_update().as_ref().map(|h| h.number));
    }
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "голова назад или повтором: {seen:?}");
    assert!(seen.iter().all(|n| nums.contains(n)), "номера не из записи: {seen:?}");
    let time = hex(&node.rec["eth_getBlockByNumber"][format!("{last:#x}")]["timestamp"]);
    until("время последнего блока", || p.heads.block_time() == Some((last, time))).await;
    assert_eq!(p.heads.at(&p.ctx).await.unwrap(), (last, time));
    // Узел стоит на последнем номере: опрос идёт, новой головы нет.
    let was = node.asked.load(Ordering::SeqCst);
    until("опрос продолжается", || node.asked.load(Ordering::SeqCst) > was + 2).await;
    assert!(!rx.has_changed().unwrap(), "повтор номера дал новую голову");
    assert!(node.other.lock().unwrap().is_empty(), "лишние запросы: {:?}", node.other.lock().unwrap());
    subs.detach_place(&p).await.unwrap();
    tokio::time::sleep(Duration::from_millis(POLL_MS)).await; // запрос, ушедший до остановки, досчитан
    let was = node.asked.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(POLL_MS * 5)).await;
    assert_eq!(node.asked.load(Ordering::SeqCst), was, "Площадка остановлена, а опрос идёт");
}

/// Голова в режиме растёт дальше записи, опрашивает её одна задача. Ошибок нет (паника теста).
async fn grows_with_one_poll(node: &Node, p: &Parts, mode: &str) {
    let was = head(p);
    node.allow(8);
    until(&format!("{mode}: голова растёт"), || head(p) > was).await;
    let (n, t) = (node.asked.load(Ordering::SeqCst), Instant::now());
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (asked, ms) = (node.asked.load(Ordering::SeqCst) - n, t.elapsed().as_millis() as usize);
    assert!(asked <= ms / POLL_MS as usize + 2, "{mode}: {asked} опросов за {ms} мс — опрос не один");
}

#[tokio::test]
async fn t2_place_market_place_on_the_record() {
    let (node, p) = start().await;
    let (tx, mut core) = mpsc::channel::<MarketEvent>(4096);
    tokio::spawn(async move { while core.recv().await.is_some() {} });
    let subs = Subs::default();
    subs.attach_place(&p, tx.clone(), true).await.unwrap();
    grows_with_one_poll(&node, &p, "П").await;
    let first = subs.place().task_ids();
    assert!(!first.is_empty());

    // П → Р: подписка удалась.
    let contract = Some("0xdAC17F958D2ee523a2206206994597C13D831ec7".parse().unwrap());
    let usdt = vec![Asset { chain: None, ticker: "USDT".into(), contract }];
    subs.subscribe(&p, usdt, tx.clone()).await.unwrap();
    assert_eq!((subs.place().mode(), subs.place().snapshot().1), (Mode::R, 0), "в Р задач Площадки нет");
    assert_eq!((notes(&p, Note::Handed).await, notes(&p, Note::Returned).await), (1, 0));
    grows_with_one_poll(&node, &p, "Р").await;

    // Р → П: рынок остановлен, Площадка прикреплена.
    subs.subscribe(&p, vec![], tx).await.unwrap();
    let again = subs.place().task_ids();
    assert_eq!((subs.place().mode(), again.len()), (Mode::P, first.len()));
    assert!(again.iter().all(|i| !first.contains(i)), "задачи Площадки прежние");
    assert_eq!(notes(&p, Note::StartedAfterStop).await, 1);
    assert_eq!(notes(&p, Note::Handed).await, 1);
    grows_with_one_poll(&node, &p, "снова П").await;
    println!("методы вне записи (Т2): {:?}", node.other.lock().unwrap());
    subs.detach_place(&p).await.unwrap();
}
