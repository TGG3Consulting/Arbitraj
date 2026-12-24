//! Файл: tests/lowload_615_tails.rs
//! Что делает: решение 615 — остатки решений 582 и 583:
//! - 583-Н: у монеты все поднятые с диска факты — откаты (или покупка прошла, а продажа откатилась): по ним одним монета не
//!   получает «не прошла», факты сняты и пулы пробуются в том же проходе (настоящий подъём из SQLite и настоящий проход
//!   tax_pass::check; узла в окружении нет — свежая проба кончается помехой, «не прошла» не ставится); хоть один факт с
//!   измеренной продажей — как раньше, без проб;
//! - 583-М12: отменённый цикл налогов посреди своего шага забирает заявку — новый цикл её получает (universe_select stop);
//! - 582 Н7: число, порядок и имена классов очереди — из одного списка (gateway/urgency.rs).
//!
//! Окружение — запись маршрута CAKE routes_2026-10-29 (tests/route_common, настоящая SQLite).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check, node::queue_demand, pools::universe_select}.

mod route_common;

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use alloy_primitives::{Address, B256};
use chrono::Utc;
use serde_json::json;
use zeroize::Zeroizing;

use arb::core::types::{CheckState, TokenTaxes};
use arb::gateway::urgency::Urgency;
use arb::gateway::wait_board::QueueSnap;
use arb::secrets::crypto::KdfParams;
use arb::settings::accounts::ROW_PROBE;
use arb::settings::scope::Scope;
use arb::storage::venue_state;
use arb::venues::bsc_dex::check::facts_disk::{self, Fact, Out, Taxes};
use arb::venues::bsc_dex::check::recheck::{By, Recheck};
use arb::venues::bsc_dex::check::tax_asks::Asks;
use arb::venues::bsc_dex::check::{facts_restore, facts_use, tax_pass};
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::node::queue_demand;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_select;

use route_common::{CAKE, USDT, clean_taxes};

/// Ключ примера EIP-155 (кошелёк строки «Пробы»; транзакций тест не шлёт).
const KEY: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };

/// Кошелёк строки «Пробы», свежая голова с временем, сумма пробы и срок фактов с диска. Ошибок нет.
async fn ready(p: &Parts) {
    let pw = || Zeroizing::new("pw".to_string());
    p.ctx.vault.create(pw(), KDF).await.unwrap();
    p.ctx.vault.change(pw(), "wallet.test.key", Some(Zeroizing::new(KEY.into())), KDF).await.unwrap();
    let a = p.ctx.settings.accounts();
    let id = a.reserve_id().await.unwrap();
    a.add(&id, "тест", "wallet.test.key", "bsc_dex", "тест").await.unwrap();
    a.map_set(ROW_PROBE, Some(&id), "тест").await.unwrap();
    let v = Scope::Venue("bsc_dex".into());
    for (n, x) in [("feed.stale_after_ms", json!(600_000)), ("check.probe_usdt", json!(20)), (facts_use::NAME, json!(3600))] {
        p.ctx.settings.set(n, v.clone(), Some(x), "тест").await.unwrap();
    }
    p.heads.observe(1);
    let now = Utc::now().timestamp() as u64;
    p.heads.remember_time(1, BlockTime { secs: now, millis: now * 1000 });
}

/// Итог пробы «покупка прошла»: продажа измерена или откатилась.
fn bought(sold: bool) -> Out {
    let clean = Taxes::of(&clean_taxes());
    let sell_pct = clean.sell_pct.filter(|_| sold);
    Out::Ok {
        gas_buy: 99_000,
        gas_approve_buy: 0,
        gas_sell: sold.then_some(99_000),
        gas_approve_sell: sold.then_some(0),
        wrap: None,
        taxes: Some(Taxes { sell_pct, ..clean }),
        single: false,
        miss: (!sold).then(|| (true, "продажа откатилась".to_string())),
    }
}

fn gone() -> Out {
    Out::Gone { unmeasured: false, text: "покупка откатилась".into() }
}

/// Первый проход налогов по фактам с диска: у первого пула монеты — `first`, у остальных — `rest`. Возвращает: прошли,
/// не прошли, осталось ли у монеты хоть одно «с диска», итог монеты.
async fn first_pass(first: fn() -> Out, rest: fn() -> Out) -> (usize, usize, bool, CheckState<TokenTaxes>) {
    let p = route_common::parts().await;
    ready(&p).await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let at = Utc::now() - chrono::Duration::seconds(600);
    let mut rows = Vec::new();
    for (i, e) in p.registry.by_coin(&CAKE).iter().enumerate() {
        let mut id = facts_disk::ident(&p.ctx, e);
        id.hashes = facts_disk::hashed(e, &id).into_iter().map(|a| (a, B256::repeat_byte(3))).collect::<BTreeMap<_, _>>();
        p.checks.facts().writer.remember(&id.hashes);
        let out = if i == 0 { first() } else { rest() };
        let f = Fact { v: facts_disk::FORMAT, at, block: 1, id, out };
        rows.push((serde_json::to_string(&e.pool.reference).unwrap(), serde_json::to_string(&f).unwrap()));
    }
    assert!(rows.len() > 1, "в записи у монеты несколько пулов");
    venue_state::save_many(p.ctx.journal.db(), p.ctx.place.id, facts_disk::KIND, rows).await.unwrap();
    facts_restore::step(&pp);
    facts_restore::restore(&pp).await;
    let list = [(CAKE, "CAKE".to_string())];
    let mut asks = Asks::new(&list, Default::default(), Default::default());
    let pass = tax_pass::check(&pp, &list, USDT, &mut HashSet::new(), &HashSet::from([CAKE]), &mut asks).await;
    let kept = p.registry.by_coin(&CAKE).iter().any(|e| p.checks.facts().fact(&e.pool.reference).is_some());
    (pass.ok, pass.failed, kept, p.checks.coin(&CAKE).unwrap().taxes)
}

#[tokio::test]
async fn coin_is_not_refused_by_disk_alone() {
    let (ok, failed, kept, state) = first_pass(gone, gone).await;
    assert_eq!((ok, failed, kept), (0, 0, false), "все факты — откаты: сняты, вердикта с диска нет");
    assert!(!matches!(state, CheckState::Failed { .. }), "{state:?}");
    let (ok, failed, kept, state) = first_pass(|| bought(false), gone).await;
    assert_eq!((ok, failed, kept), (0, 0, false), "продажа нигде не измерена — тоже свежая проба");
    assert!(!matches!(state, CheckState::Failed { .. }), "{state:?}");
    let (ok, failed, kept, state) = first_pass(|| bought(true), gone).await;
    assert_eq!((ok, failed, kept), (1, 0, true), "продажа измерена хоть в одном пуле — как раньше, с диска");
    assert!(matches!(state, CheckState::Known(_)), "{state:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_tax_cycle_gets_ask_taken_by_cancelled_one() {
    let coin = Address::repeat_byte(2);
    let all = vec![(coin, "T2".to_string())];
    let deal = By { account: "w2".into(), deal: "D1".into() };
    let r = Recheck::default();
    let (in_step, started) = tokio::sync::oneshot::channel();
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let (list, taxes, pass) = (all.clone(), r.taxes.clone(), r.pass.clone());
    // Прежний цикл: шаг без ожиданий, в конце которого он забирает заявки (как между пачками прохода).
    let old = tokio::spawn(async move {
        let mut asks = Asks::new(&list, taxes, pass);
        in_step.send(()).unwrap();
        gate.recv().unwrap();
        assert_eq!(asks.take().len(), 1, "отменённый цикл заявку забрал");
        std::future::pending::<()>().await;
    });
    started.await.unwrap();
    r.coins_by(&[coin], Some(deal.clone()));
    let mut stop = Box::pin(universe_select::stop(old));
    let early = tokio::time::timeout(Duration::from_millis(50), &mut stop).await;
    assert!(early.is_err(), "прежний цикл ещё в шаге — новый не запускается");
    go.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), stop).await.expect("прежний цикл кончился");
    let mut asks = Asks::new(&all, r.taxes.clone(), r.pass.clone());
    assert_eq!(asks.take(), all, "заявка — у нового цикла");
    assert_eq!(asks.acc.get(&coin), Some(&deal), "и счёт сделки");
}

#[test]
fn queue_classes_have_one_source() {
    assert_eq!(Urgency::ALL, queue_demand::CLASSES);
    for (i, c) in Urgency::ALL.into_iter().enumerate() {
        assert_eq!((c.idx(), queue_demand::idx(c), Urgency::NAMES[i]), (i, i, format!("{c:?}").as_str()));
    }
    let order = [Urgency::Trade, Urgency::Check, Urgency::Quote, Urgency::Background, Urgency::Verify];
    assert_eq!(Urgency::ALL.to_vec(), order.to_vec(), "порядок очереди прежний (решение 61)");
    let mut snap = QueueSnap::default();
    assert_eq!(snap.waiting.len(), Urgency::COUNT);
    snap.waiting = [1; Urgency::COUNT];
    snap.oldest_ms[Urgency::Trade.idx()] = 90;
    snap.oldest_ms[Urgency::Verify.idx()] = 40;
    assert_eq!(snap.oldest_below_trade(), Some((Urgency::Verify.idx(), 40)), "последний класс виден, Trade — нет");
}
