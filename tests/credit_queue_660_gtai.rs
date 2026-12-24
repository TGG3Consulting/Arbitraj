//! Файл: tests/credit_queue_660_gtai.rs
//! Что делает: решение 660 на записанных числах инцидента GTAI 24.12.2026 (tests/data/gtai_gate_2026-12-24) — доля по
//! очереди зачислений (credit_queue::split_for) на настоящем ядре с SQLite во временной папке. Для каждого момента
//! журнала: прежняя пропорция даёт долю, записанную живым ботом, а очередь — ждать или отдать сделке её запись.
//! G1–G5 — решения трёх сделок; G6 — живое состояние после инцидента (необъяснённого нет, остатки без прежнего остатка
//! счёта); G7 — копия в алерте устарела после совместного решения; WKC 18.11 — удержание биржи: очередь не покрыта,
//! пропорция прежняя.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/t198_common, tests/gtai_660_common.

mod gtai_660_common;
mod t198_common;

use arb::core::Core;
use arb::core::credit_apply::input;
use arb::core::credit_queue::{rest_outsider, split_for, unexplained};
use arb::core::credit_recover_try::{Kind, ours};
use arb::core::credit_split::split;
use arb::core::deal::{Deal, Step};
use arb::core::remain_others::on_account;
use arb::core::types::VenueId;
use arb::gateway::contract::VenueKind;
use gtai_660_common::{coming, deal, decided_early, n};
use rust_decimal::Decimal;
use t198_common::d;

const V: &str = "gate";
const T: &str = "GTAI";

/// Ядро с биржей gate и сделками в учёте.
async fn core_with(name: &str, deals: &[&Deal]) -> Core {
    let core = t198_common::start(name).await;
    let kinds = vec![
        (VenueId(V.into()), VenueKind::Cex),
        (VenueId("mexc".into()), VenueKind::Cex),
        (VenueId("bsc_dex".into()), VenueKind::Dex),
    ];
    *core.inner.kinds.write().unwrap() = kinds;
    for x in deals {
        arb::core::ledger::save(&core, x).await;
    }
    core
}

/// Доля сделки `x` при факте `f`: (пока ждать можно, когда ждать больше нельзя).
fn share(core: &Core, x: &Deal, f: Decimal) -> (Option<Decimal>, Decimal) {
    let o = on_account(core, x, &x.at);
    let q = |last| split_for(core, x, f, &o, last).and_then(|s| s.share_of(&x.id));
    let was = split(&input(core, x, f, &o)).share_of(&x.id);
    if q(false).is_none() {
        assert_eq!(q(true), was, "по пределу — прежняя пропорция");
    }
    (q(false), was.unwrap())
}

#[tokio::test]
async fn g1_first_waits_when_only_old_coins_are_visible() {
    let (a, b, c) = (deal(0, V, T), coming(1, V, T), coming(2, V, T));
    let core = core_with("g1-660", &[&a, &b, &c]).await;
    let got = share(&core, &a, n("/deals/0/on_account"));
    assert_eq!(got, (None, n("/deals/0/share_was")));
}

#[tokio::test]
async fn g2_first_gets_its_record_while_second_waits() {
    let (a, b, c) = (deal(0, V, T), deal(1, V, T), coming(2, V, T));
    let core = core_with("g2-660", &[&a, &b, &c]).await;
    let (now, was) = share(&core, &a, n("/deals/1/on_account"));
    assert_eq!(now, Some(n("/deals/0/record")));
    assert_eq!(was, d("4130.04171"), "пропорция отдала бы часть второй");
}

#[tokio::test]
async fn g3_g4_second_never_takes_coins_of_first() {
    let (a, b, c) = (deal(0, V, T), deal(1, V, T), coming(2, V, T));
    let core = core_with("g3-660", &[&a, &b, &c]).await;
    let fact = n("/deals/1/on_account");
    assert_eq!(share(&core, &b, fact), (None, n("/deals/1/share_was")));
    // G4: первая решена (4505) — у второй на счёте ничего, и по пределу тоже.
    let mut a = a;
    arb::core::credit_fact::confirm(&mut a, d("4505"), arb::core::credit_fact::Basis::Balance);
    arb::core::ledger::save(&core, &a).await;
    assert_eq!(share(&core, &b, fact), (None, Decimal::ZERO));
}

#[tokio::test]
async fn g5_third_waits_behind_first_and_rest_of_second() {
    let mut a = deal(0, V, T);
    a.step = Step::WaitingHuman;
    let mut b = decided_early(1, V, T);
    b.step = Step::Stuck;
    let c = deal(2, V, T);
    let core = core_with("g5-660", &[&a, &b, &c]).await;
    let got = share(&core, &c, n("/deals/2/on_account"));
    assert_eq!(got, (None, n("/deals/2/share_was")));
}

/// Живое состояние после инцидента (баланс 16:19:38): первой хватает, всё на счёте объяснено; третья и вторая делят
/// остаток без прежних монет счёта.
#[tokio::test]
async fn g6_live_state_is_resolvable() {
    let (mut a, mut b, mut c) = (
        deal(0, V, T),
        decided_early(1, V, T),
        decided_early(2, V, T),
    );
    (a.step, b.step, c.step) = (Step::WaitingHuman, Step::Halted, Step::WaitingHuman);
    let core = core_with("g6-660", &[&a, &b, &c]).await;
    let fact = n("/later_balance/free");
    assert_eq!(share(&core, &a, fact).0, Some(n("/deals/0/record")));
    let o = on_account(&core, &a, &a.at);
    let (left, allow) = unexplained(&core, &a, fact, &o, Decimal::ZERO);
    assert_eq!((left, allow), (Decimal::ZERO, Decimal::ZERO));
    // Ручной депозит в одну монету — уже необъяснённый.
    let more = unexplained(&core, &a, fact + Decimal::ONE, &o, Decimal::ZERO);
    assert_eq!(more.0, Decimal::ONE);
    // Первая решена — тихий момент: третьей её запись, второй её остаток, прежние 0.63134 — никому.
    arb::core::credit_fact::confirm(&mut a, d("4505"), arb::core::credit_fact::Basis::Balance);
    arb::core::ledger::save(&core, &a).await;
    let o = on_account(&core, &c, &c.at);
    assert!(arb::core::credit_rest::busy(&core, &c, &o).is_none());
    assert_eq!(rest_outsider(&core, &c, &o), n("/outsider"));
    let rest = |x: &Deal| arb::core::credit_fact::rest(x).unwrap();
    let parts = [(c.qty, rest(&c)), (b.qty, rest(&b))];
    let pool = fact - o.qty - n("/outsider");
    let got = arb::core::credit_rest::share_out(pool, &parts, 5);
    assert_eq!(got, vec![d("3269"), d("34.04172")]);
    assert_eq!(
        fact - d("4505") - got[0] - got[1],
        d("1.58962"),
        "без хозяина"
    );
}

/// Третью решил совместно круг остатков, а её алерт хранит прежнюю копию (1909.08927 и остаток) — вид Stale.
#[tokio::test]
async fn g7_stale_copy_is_recognized() {
    let c = decided_early(2, V, T);
    let core = core_with("g7-660", &[&c]).await;
    arb::core::manual::raise_alert(&core, c.clone(), None, "убыток".into(), None).await;
    let (alert, copy) = {
        let m = core.inner.alerts.lock().unwrap();
        m.values().next().cloned().unwrap()
    };
    let enough = arb::core::credit_queue::enough(&core, &copy);
    let mut mem = copy.clone();
    assert_eq!(ours(&copy, &alert, &mem, enough), Some(Kind::Rest));
    let full = n("/deals/2/record");
    arb::core::credit_fact::confirm(&mut mem, full, arb::core::credit_fact::Basis::Balance);
    assert_eq!(ours(&copy, &alert, &mem, enough), Some(Kind::Stale));
    // Копия с полной решённой долей — количество окончательно: алерт решает только человек.
    assert_eq!(ours(&mem, &alert, &mem, enough), None);
}

/// WKC 18.11 (MEXC удержал 2 %): монет меньше записей — очередь не покрыта, по пределу доли прежние.
#[tokio::test]
async fn wkc_hold_keeps_old_shares() {
    use t198_common::{credited, j, journal};
    let w = journal();
    let a = credited("660-W1", "mexc", j(&w, "/deals/0/deposit_record"));
    let mut b = credited("660-W2", "mexc", j(&w, "/deals/1/deposit_record"));
    b.credit.as_deref_mut().unwrap().at =
        a.credit.as_deref().unwrap().at + chrono::Duration::seconds(1);
    let core = core_with("wkc-660", &[&a, &b]).await;
    let fact = j(&w, "/reconcile/on_venue");
    for x in [&a, &b] {
        let (now, was) = share(&core, x, fact);
        assert_eq!(now, None);
        assert!(was > Decimal::ZERO && was < x.qty);
    }
}
