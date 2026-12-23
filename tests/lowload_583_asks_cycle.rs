//! Файл: tests/lowload_583_asks_cycle.rs
//! Что делает: решение 583, М12 (суд 23.12), продолжение tests/lowload_583_asks.rs на том же окружении (запись маршрута CAKE
//! routes_2026-10-29, настоящая SQLite; кошелька проб нет — узел не нужен):
//! - счёт сделки: при ожидании остаётся, новый счёт не снимается итогом старого; отменённый цикл отдаёт заявку и счёт
//!   новому, сделанные заявки не возвращаются;
//! - проход конечен, когда одну монету просят перед каждой пачкой;
//! - весь цикл tax_cycle::taxes: очередь между проходами — как раньше, монета уходит в очередь пробы пулов.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::check::{probe_order, recheck, tax_asks, tax_cycle}.

mod route_common;

use std::collections::HashSet;
use std::time::Duration;

use alloy_primitives::{Address, B256, U256};
use chrono::Utc;
use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::probe_order::Order;
use arb::venues::bsc_dex::check::recheck::{By, Recheck};
use arb::venues::bsc_dex::check::tax_asks::Asks;
use arb::venues::bsc_dex::check::tax_cycle;
use arb::venues::bsc_dex::check::tax_pass::Res;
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

/// Окружение: свежая голова с временем, по одной монете в пачке. Ошибок нет.
async fn env() -> Parts {
    let p = route_common::parts().await;
    let v = Scope::Venue("bsc_dex".into());
    for (n, x) in [("feed.stale_after_ms", json!(600_000)), ("check.probe_parallel", json!(1))] {
        p.ctx.settings.set(n, v.clone(), Some(x), "тест").await.unwrap();
    }
    let now = Utc::now().timestamp() as u64;
    p.heads.observe(1);
    p.heads.remember_time(1, BlockTime { secs: now, millis: now * 1000 });
    p
}

#[test]
fn account_survives_wait_newer_deal_and_cancel() {
    let (all, r) = (list(3), Recheck::default());
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    let mut done = Vec::new();
    r.coins_by(&[coin(2)], Some(by("D1")));
    assert_eq!(asks.take(), vec![(coin(2), "T2".to_string())]);
    asks.deal(coin(2), Res::Wait, &mut done);
    asks.done(&coin(2));
    assert_eq!(asks.acc.get(&coin(2)), Some(&by("D1")), "сбой узла — повтор тем же кошельком");
    // Цикл отменён (пересподписка): счёт и новая заявка по той же монете — у нового цикла, счёт — более новый.
    r.coins_by(&[coin(3)], Some(by("D3")));
    asks.take();
    drop(asks);
    r.coins_by(&[coin(2)], Some(by("D2")));
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    assert_eq!(asks.take().len(), 2, "обе заявки целы");
    assert_eq!((asks.acc.get(&coin(2)), asks.acc.get(&coin(3))), (Some(&by("D2")), Some(&by("D3"))));
    for a in [coin(2), coin(3)] {
        asks.deal(a, Res::Ok, &mut done);
        asks.done(&a);
    }
    assert!(asks.acc.is_empty());
    assert_eq!(done, vec![(coin(2), Res::Ok), (coin(3), Res::Ok)], "итог на монету — последний");
    drop(asks);
    assert!(Asks::new(&all, r.taxes.clone(), r.pass.clone()).take().is_empty(), "сделанные заявки не возвращаются");
}

#[tokio::test]
async fn pass_ends_when_one_coin_is_asked_every_batch() {
    let p = env().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let hot = [(coin(1), "T1".to_string())];
    let mut o = Order::new(&pp, &list(50), USDT).await;
    let mut order = Vec::new();
    loop {
        if o.open() > 0 {
            o.ask(&pp, &hot);
        }
        let Some((a, _)) = o.next(&pp) else { break };
        order.push(a);
        assert!(order.len() <= 101, "проход не кончается");
    }
    let hot = order.iter().filter(|a| **a == coin(1)).count();
    assert_eq!(order.len() - hot, 49, "все остальные монеты посещены по разу");
    assert!(hot >= 25, "и заявки не голодают: {hot}");
}

#[tokio::test]
async fn cycle_takes_ask_between_passes() {
    let p = env().await;
    p.ctx.settings.set("tax.recheck_interval_s", Scope::Global, Some(json!(3600)), "тест").await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let pp = p.pools(tx);
    let r = Recheck::default();
    let cycle = tax_cycle::taxes(pp, list(3).into_iter().collect(), USDT, (r.taxes.clone(), r.pass.clone()));
    let watch = async {
        r.pass.notified().await;
        assert_eq!(r.pass.take().0.len(), 3, "полный проход — все монеты");
        r.taxes.add(&[coin(2)]);
        r.pass.notified().await;
        assert_eq!(r.pass.take().0, HashSet::from([coin(2)]), "между проходами — монета очереди");
    };
    let drain = async { while rx.recv().await.is_some() {} };
    let all = async {
        tokio::select! {
            _ = cycle => unreachable!("цикл постоянный"),
            _ = drain => unreachable!("канал жив"),
            _ = watch => {}
        }
    };
    tokio::time::timeout(Duration::from_secs(30), all).await.expect("заявка взята между проходами");
}
