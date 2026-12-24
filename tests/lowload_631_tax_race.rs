//! Файл: tests/lowload_631_tax_race.rs
//! Что делает: решение 631 (б) — пересподписка рынка запускает новый цикл налогов раньше, чем отменён прежний
//! (resubscribe.rs subscribe_locked):
//! - «Перепроверить», нажатое, пока живы оба, — у нового цикла, один раз и сразу; прежний, ждавший очередь первым, заявку не
//!   получает и сигнал не теряет;
//! - заявка, взятая прежним и не законченная, — у нового; конец её пробы у прежнего заявку нового не закрывает;
//! - настоящий цикл tax_cycle::taxes рядом с прежним: заявка между проходами выполнена;
//! - причина ожидания нового цикла готовый вердикт прежнего не отбрасывает и записанный не заменяет;
//! - итог, начатый раньше, не затирает начатый позже: факты пула, монета, событие ядру, итог кошелька сделки.
//!
//! Окружение — запись маршрута CAKE routes_2026-10-29 (tests/route_common).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::check::{recheck, tax_asks, tax_cycle, newest}.

mod route_common;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use chrono::Utc;
use serde_json::json;

use arb::core::types::{CheckState, CoinCheck, PoolRef};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::deal_taxes::DealTax;
use arb::venues::bsc_dex::check::recheck::{By, Recheck};
use arb::venues::bsc_dex::check::tax_asks::Asks;
use arb::venues::bsc_dex::check::tax_cycle;
use arb::venues::bsc_dex::node::head_age::BlockTime;

use route_common::{CAKE, CAKE_USDT_PCS, USDT};

fn coin(n: u8) -> Address {
    Address::repeat_byte(n)
}

fn list(n: u8) -> Vec<(Address, String)> {
    (1..=n).map(|i| (coin(i), format!("T{i}"))).collect()
}

/// Прежний цикл: стоит между проходами и ждёт очередь. Возвращает задачу; кончится, только если заявку получит он.
async fn waiting_cycle(r: &Recheck) -> tokio::task::JoinHandle<Vec<(Address, String)>> {
    let (taxes, pass) = (r.taxes.clone(), r.pass.clone());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let h = tokio::spawn(async move {
        let all = list(3);
        let mut asks = Asks::new(&all, taxes, pass);
        tx.send(()).unwrap();
        asks.next().await
    });
    rx.await.unwrap();
    tokio::task::yield_now().await;
    h
}

#[tokio::test]
async fn ask_during_resubscribe_runs_once_in_new_cycle() {
    let (r, all) = (Recheck::default(), list(3));
    let old = waiting_cycle(&r).await;
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    let deal = By { account: "w2".into(), deal: "D1".into() };
    r.coins_by(&[coin(2)], Some(deal.clone()));
    let got = tokio::time::timeout(Duration::from_secs(5), asks.next()).await.expect("новый цикл не ждёт следующего");
    assert_eq!(got, vec![(coin(2), "T2".to_string())]);
    assert_eq!(asks.acc.get(&coin(2)), Some(&deal));
    let more = tokio::time::timeout(Duration::from_millis(50), asks.next()).await;
    assert!(more.is_err(), "второй раз не выдаётся");
    assert!(!old.is_finished(), "прежний цикл заявку не получил");
    old.abort();
}

#[test]
fn unfinished_ask_moves_to_new_cycle_and_old_cannot_close_it() {
    let (r, all) = (Recheck::default(), list(3));
    let mut old = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    r.coins(&[coin(1), coin(2)]);
    assert_eq!(old.take().len(), 2);
    old.done(&coin(1));
    let mut new = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    assert_eq!(new.take(), vec![(coin(2), "T2".to_string())], "законченная не повторяется, недоделанная — у нового");
    old.done(&coin(2));
    r.coins(&[coin(3)]);
    assert!(old.take().is_empty(), "сменённый цикл не берёт ничего");
    // Новый отменён, не закончив: конец пробы у прежнего заявку не снял.
    let mut last = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    assert_eq!(last.take(), list(3)[1..].to_vec());
    last.done(&coin(2));
    last.done(&coin(3));
    assert!(Asks::new(&all, r.taxes.clone(), r.pass.clone()).take().is_empty(), "вечно «в работе» не остаётся");
}

#[tokio::test]
async fn real_cycle_takes_ask_while_old_one_is_alive() {
    let p = route_common::parts().await;
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set("feed.stale_after_ms", v, Some(json!(600_000)), "тест").await.unwrap();
    p.ctx.settings.set("tax.recheck_interval_s", Scope::Global, Some(json!(3600)), "тест").await.unwrap();
    let now = Utc::now().timestamp() as u64;
    p.heads.observe(1);
    p.heads.remember_time(1, BlockTime { secs: now, millis: now * 1000 });
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let r = Recheck::default();
    let old = waiting_cycle(&r).await;
    let cycle = tax_cycle::taxes(p.pools(tx), list(3).into_iter().collect(), USDT, (r.taxes.clone(), r.pass.clone()));
    let watch = async {
        r.pass.notified().await;
        assert_eq!(r.pass.take().0.len(), 3, "первый проход нового цикла");
        r.coins(&[coin(2)]);
        // Сигнал пробы пулов приходит и от самой кнопки — ждём, пока цикл налогов вернёт монету после своей проверки.
        r.pass.take();
        r.pass.notified().await;
        while r.pass.take().0 != HashSet::from([coin(2)]) {
            r.pass.notified().await;
        }
    };
    let drain = async { while rx.recv().await.is_some() {} };
    let all = async {
        tokio::select! {
            _ = cycle => unreachable!("цикл постоянный"),
            _ = drain => unreachable!("канал жив"),
            _ = watch => {}
        }
    };
    tokio::time::timeout(Duration::from_secs(30), all).await.expect("заявка выполнена при живом прежнем цикле");
    assert!(!old.is_finished());
    old.abort();
}

#[tokio::test]
async fn late_result_does_not_replace_newer() {
    let p = route_common::parts().await;
    let c = &p.checks;
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    let old = Instant::now();
    let new = old + Duration::from_millis(1);
    assert!(c.probed(&r, new, |f| f.gas_buy = Some(2)));
    let generation = c.generation();
    assert!(!c.probed(&r, old, |f| f.gas_buy = Some(1)), "опоздавшая проба не пишется");
    assert_eq!((c.pool_arc(&r).gas_buy, c.generation()), (Some(2), generation));
    assert!(c.facts().newest.late(&r, old) && !c.facts().newest.late(&r, new));

    let base = c.coin(&CAKE).unwrap();
    let failed = |why: &str| CoinCheck { taxes: CheckState::Failed { reason: why.into() }, ..base.clone() };
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    assert!(c.tell(&tx, new, failed("новый")).await);
    assert!(c.tell(&tx, old, failed("старый")).await, "канал жив, итог пропущен");
    assert_eq!(c.coin(&CAKE).unwrap().taxes, failed("новый").taxes);
    assert!(matches!(rx.try_recv(), Ok(MarketEvent::CoinCheck(x)) if x.taxes == failed("новый").taxes));
    assert!(rx.try_recv().is_err(), "ядро опоздавшего не видит");

    let deal = |why: &str| DealTax { account: "w2".into(), check: failed(why), pools: HashMap::new() };
    assert!(c.put_deal_from(new, "D1", CAKE, deal("новый")));
    assert!(!c.put_deal_from(old, "D1", CAKE, deal("старый")));
    assert!(c.put_deal_from(old, "D2", CAKE, deal("другая сделка")));
    assert_eq!(c.deal_tax("D1", &CAKE).unwrap().check.taxes, failed("новый").taxes);
}

#[tokio::test]
async fn wait_reason_is_not_newer_than_verdict() {
    let p = route_common::parts().await;
    let c = &p.checks;
    let known = c.coin(&CAKE).unwrap();
    let wait = |a: Address| {
        let mut w = CoinCheck { taxes: CheckState::NotChecked, wait: Some("узел не ответил".into()), ..known.clone() };
        w.asset.contract = Some(a);
        w
    };
    let started = Instant::now();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    // Монета без вердикта: новый цикл записал ожидание, прежний принёс вердикт, начатый раньше.
    c.tell_wait(&tx, wait(coin(7))).await;
    assert!(matches!(c.coin(&coin(7)).unwrap().taxes, CheckState::NotChecked));
    let mut verdict = known.clone();
    verdict.asset.contract = Some(coin(7));
    assert!(c.tell(&tx, started, verdict).await);
    assert_eq!(c.coin(&coin(7)).unwrap().taxes, known.taxes, "вердикт записан");
    c.tell_wait(&tx, wait(coin(7))).await;
    assert_eq!(c.coin(&coin(7)).unwrap().taxes, known.taxes, "ожидание вердикт не заменяет");
    assert!(matches!(rx.try_recv(), Ok(MarketEvent::CoinCheck(x)) if x.taxes == CheckState::NotChecked));
    assert!(matches!(rx.try_recv(), Ok(MarketEvent::CoinCheck(x)) if x.taxes == known.taxes), "ядру — вердикт последним");
    assert!(rx.try_recv().is_err());
}
