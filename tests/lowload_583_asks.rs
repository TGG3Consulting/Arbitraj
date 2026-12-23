//! Файл: tests/lowload_583_asks.rs
//! Что делает: решение 583, М12 (суд 23.12) — заявки «Перепроверить» и перепроверка после отката продажи выхода внутри
//! прохода налогов. Настоящий проход check/tax_pass.rs check с настоящими очередями (check/recheck.rs) и заявками
//! (check/tax_asks.rs) в окружении записи маршрута CAKE routes_2026-10-29 (tests/route_common, настоящая SQLite); кошелька
//! проб нет, поэтому итог каждой монеты — «не задана настройка» и узел не нужен: проверяется порядок и число проверок
//! (Pass::done), а не ответы узла. Заявки приходят во время прохода — по событию ядру о проверенной монете. Проверки:
//! - заявка до первой пачки, в середине, на монету текущей пачки и в последней пачке; две заявки по одной монете — одна проба;
//! - счёт сделки: проверяется его кошельком только своя монета и один раз; монета не из цикла — мимо;
//! - пустая очередь — прежний порядок. Продолжение — tests/lowload_583_asks_cycle.rs.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::check::{probe_order, recheck, tax_asks, tax_pass}.

mod route_common;

use std::collections::HashSet;

use alloy_primitives::{Address, B256, U256};
use chrono::Utc;
use serde_json::json;

use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::probe_order::Order;
use arb::venues::bsc_dex::check::recheck::{By, Recheck};
use arb::venues::bsc_dex::check::tax_asks::Asks;
use arb::venues::bsc_dex::check::tax_pass::{self, Pass, Res};
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;

use route_common::USDT;

/// Монета номер `i` (условный адрес без пулов). Ошибок нет.
fn coin(i: u64) -> Address {
    Address::from_word(B256::from(U256::from(i)))
}

fn list(n: u64) -> Vec<(Address, String)> {
    (1..=n).map(|i| (coin(i), format!("T{i}"))).collect()
}

fn by(deal: &str) -> By {
    By { account: "w2".into(), deal: deal.into() }
}

/// Окружение: свежая голова с временем, `width` монет в пачке. Ошибок нет.
async fn env(width: u64) -> Parts {
    let p = route_common::parts().await;
    let v = Scope::Venue("bsc_dex".into());
    for (n, x) in [("feed.stale_after_ms", json!(600_000)), ("check.probe_parallel", json!(width))] {
        p.ctx.settings.set(n, v.clone(), Some(x), "тест").await.unwrap();
    }
    let now = Utc::now().timestamp() as u64;
    p.heads.observe(1);
    p.heads.remember_time(1, BlockTime { secs: now, millis: now * 1000 });
    p
}

/// Один настоящий проход монет 1..=n; `on(номер монеты)` — по событию ядру о её проверке (канал на одно событие: проход
/// ждёт, пока его прочтут). Возвращает: проход и порядок проверенных монет. Ошибок нет.
async fn pass(p: &Parts, asks: &mut Asks<'_>, n: u64, mut on: impl FnMut(u64)) -> (Pass, Vec<u64>) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let pp = p.pools(tx);
    let (all, mut seen, firsts) = (list(n), HashSet::new(), HashSet::new());
    let job = tax_pass::check(&pp, &all, USDT, &mut seen, &firsts, asks);
    let feed = async {
        while let Some(ev) = rx.recv().await {
            if let MarketEvent::CoinCheck(c) = ev {
                on(U256::from_be_bytes(c.asset.contract.unwrap().into_word().0).to::<u64>());
            }
        }
    };
    let got = tokio::select! {
        x = job => x,
        _ = feed => unreachable!("канал ядра держит проход"),
    };
    let order = got.done.iter().map(|(a, r)| {
        assert_eq!(*r, Res::Config, "кошелька нет — итог без узла");
        U256::from_be_bytes(a.into_word().0).to::<u64>()
    });
    let order = order.collect();
    (got, order)
}

fn count(order: &[u64], i: u64) -> usize {
    order.iter().filter(|x| **x == i).count()
}

#[tokio::test]
async fn empty_queue_keeps_order() {
    for width in [1, 3] {
        let p = env(width).await;
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        let pp = p.pools(tx);
        let mut plain = Order::new(&pp, &list(7), USDT).await;
        let want: Vec<Address> = std::iter::from_fn(|| plain.next(&pp)).map(|x| x.0).collect();
        let (all, r) = (list(7), Recheck::default());
        let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
        let (got, order) = pass(&p, &mut asks, 7, |_| {}).await;
        assert_eq!(order.iter().map(|i| coin(*i)).collect::<Vec<_>>(), want);
        assert!(got.asked.is_empty() && got.deal_done.is_empty() && r.pass.take().0.is_empty());
    }
}

#[tokio::test]
async fn ask_before_first_batch_goes_first_once() {
    let p = env(1).await;
    let (all, r) = (list(8), Recheck::default());
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    r.taxes.add(&[coin(5)]); // не заявка (срок замера, факты с диска) — ждёт конца прохода, как раньше
    r.coins(&[coin(7)]);
    r.pass.take();
    let (_, order) = pass(&p, &mut asks, 8, |_| {}).await;
    assert_eq!(order, vec![7, 1, 2, 3, 4, 5, 6, 8], "первой и одна проба — и на заявку, и на проход");
    assert_eq!(r.pass.take().0, HashSet::from([coin(7)]), "сразу в очередь пробы пулов через исполнитель");
    assert_eq!(r.taxes.take().0, HashSet::from([coin(5)]));
}

#[tokio::test]
async fn ask_mid_pass_repeats_visited_and_merges() {
    let p = env(1).await;
    let (all, r) = (list(9), Recheck::default());
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    let q = r.clone();
    let (got, order) = pass(&p, &mut asks, 9, |i| {
        if i == 3 {
            q.coins(&[coin(1)]);
            q.coins(&[coin(1), coin(9)]); // вторая заявка по монете 1 — та же проба
        }
    })
    .await;
    assert_eq!((order.len(), count(&order, 1), count(&order, 9)), (10, 2, 1), "{order:?}");
    let again = order.iter().rposition(|x| *x == 1).unwrap();
    assert!((3..=5).contains(&again), "не позже пачки после заявки: {order:?}");
    assert_eq!(order[again + 1], 9, "{order:?}");
    assert_eq!(got.waiting.iter().filter(|w| w.0 == coin(1)).count(), 1, "ждёт один раз");
}

#[tokio::test]
async fn ask_for_coin_in_batch_repeats_after_it() {
    let p = env(3).await;
    let (all, r) = (list(9), Recheck::default());
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    let q = r.clone();
    let (_, order) = pass(&p, &mut asks, 9, |i| {
        if i == 4 {
            q.coins(&[coin(5)]); // пачка 4, 5, 6 уже пробована, итог 5 ещё не записан
        }
    })
    .await;
    assert_eq!((order.len(), count(&order, 5)), (10, 2), "{order:?}");
    assert_eq!(order[6], 5, "первой в следующей пачке: {order:?}");
}

#[tokio::test]
async fn ask_in_last_batch_is_left_for_cycle() {
    let p = env(4).await;
    let (all, r) = (list(4), Recheck::default());
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    let q = r.clone();
    let (_, order) = pass(&p, &mut asks, 4, |i| {
        if i == 1 {
            q.coins(&[coin(2)]);
        }
    })
    .await;
    assert_eq!(order, vec![1, 2, 3, 4], "проход кончился");
    assert_eq!(asks.take(), vec![(coin(2), "T2".to_string())], "заявка цела — её берёт цикл сразу после прохода");
}

#[tokio::test]
async fn deal_account_checks_only_its_coin() {
    let p = env(1).await;
    let (all, r) = (list(6), Recheck::default());
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    let q = r.clone();
    let (got, order) = pass(&p, &mut asks, 6, |i| {
        if i == 2 {
            q.coins_by(&[coin(1)], Some(by("D1")));
            q.coins_by(&[coin(77)], Some(by("D77"))); // монета не из цикла
        }
    })
    .await;
    assert_eq!((order.len(), count(&order, 1), count(&order, 77)), (7, 2, 0), "{order:?}");
    assert_eq!(got.deal_done, vec![(coin(1), Res::Config)], "кошельком сделки — одна монета, один раз");
    assert!(asks.acc.is_empty(), "итог есть — счёт снят");
    p.ctx.journal.flushed().await;
    let log = p.ctx.journal.list(1000, None).await.unwrap();
    let deals: Vec<&str> = log.iter().filter(|x| x.kind == "dex.tax_recheck").map(|x| x.message.as_str()).collect();
    assert_eq!(deals.len(), 1, "{deals:?}");
    assert!(deals[0].starts_with("D1 T1:"), "{deals:?}");
}
