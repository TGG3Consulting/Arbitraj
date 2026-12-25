//! Файл: tests/credit_decide_660.rs
//! Что делает: решение 660 — ПРОВЕРКА МЕХАНИЗМА (не запись живого случая; суммы заданы тестом): очередь зачислений
//! (credit_queue.rs) и решение доли под замком счёта (credit_decide.rs) на ядре с SQLite во временной папке.
//! K1–K3 — порядок зачислений, равное время, удержание без замера; K8 — продажа с неизвестным исходом в резерве; K12 —
//! решение под взятым замком счёта не берёт замок сделок дважды; сверка — сумма наблюдаемых долей не больше баланса.
//! Порядок двух сделок на читаемом балансе — tests/credit_decide_order_660.rs.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core; tests/t198_common.

mod t198_common;

use std::time::Duration;

use arb::core::Core;
use arb::core::credit_decide::{Decided, decide_in};
use arb::core::credit_fact::{Basis, confirm, set_rest};
use arb::core::credit_queue::split_for;
use arb::core::deal::{Deal, Step};
use arb::core::remain_others::on_account;
use rust_decimal::Decimal;
use t198_common::{credited, d};

/// Сделка BTC на `v`, ждёт доли: запись `r`, посторонних `u`, зачислена на `sec`-й секунде.
fn deal(id: &str, v: &str, r: &str, u: &str, sec: i64) -> Deal {
    let mut a = credited(id, v, d(r));
    a.direction.asset.ticker = "BTC".into();
    let c = a.credit.as_deref_mut().unwrap();
    c.at = chrono::DateTime::from_timestamp(1_800_000_000 + sec, 0).unwrap();
    (c.outsider, c.outsider_at) = (Some(d(u)), Some(c.at));
    a
}

async fn save(core: &Core, list: &[&Deal]) {
    for x in list {
        arb::core::ledger::save(core, x).await;
    }
}

fn mem(core: &Core, id: &str) -> Deal {
    core.inner.deals.lock().unwrap().get(id).cloned().unwrap()
}

/// Подтверждённая доля сделки в учёте (нет — 0).
fn own(core: &Core, id: &str) -> Decimal {
    mem(core, id).credit.unwrap().share.unwrap_or_default()
}

/// K1, K2, K3, K8: чей депозит раньше — тот первый; время равное — по ID; монет меньше записи — ждать, по пределу
/// пропорция; продажа с неизвестным исходом держит своё количество в резерве.
#[tokio::test]
async fn queue_order_hold_and_reserve() {
    let core = t198_common::start("k1-660").await;
    let (a, b) = (
        deal("660-A", "mexc", "100", "0", 0),
        deal("660-B", "mexc", "100", "0", 0),
    );
    save(&core, &[&a, &b]).await;
    let get = |x: &Deal, f: &str, last| {
        let o = on_account(&core, x, &x.at);
        split_for(&core, x, d(f), &o, last).and_then(|s| s.share_of(&x.id))
    };
    assert_eq!(
        get(&a, "100", false),
        Some(d("100")),
        "время равное — по ID"
    );
    assert_eq!(get(&b, "100", false), None);
    assert_eq!(get(&b, "200", false), Some(d("100")));
    // K3: биржа удержала 2 % у обеих, замера нет — никто не покрыт, по пределу удержание несёт поздняя.
    assert_eq!(get(&a, "98", false), None);
    assert_eq!(
        get(&a, "196", true),
        Some(d("100")),
        "ранняя мала — покрыта"
    );
    assert_eq!(get(&b, "196", false), None);
    assert_eq!(
        get(&b, "196", true),
        Some(d("96")),
        "поздней — остаток после записи ранней"
    );
    // K8: у третьей продажа с неизвестным исходом — её 50 не раздаются.
    let mut u = deal("660-U", "mexc", "50", "0", 5);
    confirm(&mut u, d("50"), Basis::Balance);
    u.sale_unsure = true;
    save(&core, &[&u]).await;
    assert_eq!(get(&a, "149", false), None);
    assert_eq!(get(&a, "150", false), Some(d("100")));
}

/// По пределу поздней — остаток после записи ранней (130 − 100), а до своей записи — «не присвоено»: сделка с ним не
/// закроется, и свой депозит, пришедший позже, не останется без хозяина.
#[tokio::test]
async fn later_keeps_rest_up_to_its_record() {
    let core = t198_common::start("rest-660").await;
    let a = deal("660-E1", "mexc", "100", "0", 0);
    let mut b = deal("660-E2", "mexc", "100", "0", 1);
    save(&core, &[&a, &b]).await;
    assert!(arb::core::remain_fact::apply_fact(&core, &mut b, d("130")).await);
    let rest = arb::core::credit_fact::rest(&b);
    assert_eq!((b.qty, rest), (d("30"), Some(d("70"))));
}

/// K12: тело решения под уже взятым замком счёта при живых сделках — без взаимной блокировки (повторный Mutex
/// остановил бы поток навсегда: ждём ответ не дольше 20 с).
#[test]
fn decision_under_account_lock_does_not_deadlock() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let core = t198_common::start("k12-660").await;
            let mut a = deal("660-L1", "mexc", "100", "0", 0);
            let b = deal("660-L2", "mexc", "100", "0", 1);
            let mut c = deal("660-L3", "mexc", "30", "0", 2);
            confirm(&mut c, d("20"), Basis::Balance);
            set_rest(&mut c, d("10"));
            save(&core, &[&a, &b, &c]).await;
            let _g = arb::core::credit_lock::fact(&a.at, a.held_asset()).await;
            let o = on_account(&core, &a, &a.at);
            let r = decide_in(&core, &mut a, &Ok(d("130")), &o, false, None);
            tx.send((matches!(r, Decided::Done(_)), own(&core, "660-L1")))
                .unwrap();
        });
    });
    let got = rx.recv_timeout(Duration::from_secs(20));
    assert_eq!(got.expect("взаимная блокировка"), (true, d("100")));
}

/// Сверка: две ждущие без задачи по 100 при балансе 100 — наблюдаемые доли 100 и 0: сумма не выше баланса, ложного
/// расхождения нет.
#[tokio::test]
async fn observed_shares_fit_the_balance() {
    use arb::core::credit_halted::{observe, observed};
    let core = t198_common::start("obs-660").await;
    let mut list = [
        deal("660-O1", "mexc", "100", "0", 0),
        deal("660-O2", "mexc", "100", "0", 1),
    ];
    for x in &mut list {
        x.step = Step::WaitingHuman;
        arb::core::ledger::save(&core, x).await;
    }
    let key = arb::core::reconcile_key::key(&core, &list[0].direction.asset, &list[0].at);
    observe(&core, &list[0].at, &key, d("100")).await;
    assert_eq!(observed(&list[0]), Some(d("100")));
    assert_eq!(observed(&list[1]), Some(d("0")));
}
