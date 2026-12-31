//! Файл: tests/core_net_chain_489_flush_mid.rs
//! Что делает: TASKS T489-05 — промежуточное состояние учёта памяти при общем возврате группы (coin_group_flush.rs
//! flush): носитель и копии вносятся одним захватом замка deals ДО первого ledger::save. Подписчик — ожидание ядра
//! coin_wake (ledger::save будит его после записи в учёт памяти и до записи в базу): он читает учёт в момент первого
//! сохранения общего возврата (носитель A). До правки 489 (ревью 4) учёт в этот момент был «A уже с частью „идёт“ на
//! всю сумму, B ещё ждёт» — сумма задвоена (3 вместо 2); теперь — держатель сети есть, сумма 2. Тот же путь ядра, что
//! tests/core_net_chain_489_flush.rs (t489_common bare, сделки — ledger::save). Моков нет.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (coin_group, coin_key, coin_ride, deal, deal_group, ledger, net_hold), t489_common.

mod t489_common;

use rust_decimal::Decimal;

use arb::core::coin_key::CoinKey;
use arb::core::coin_ride::Ride;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::net_hold::holds_net;
use arb::core::types::DexAccountId;
use t489_common::deals::new_deal;
use t489_common::{arb_chain, bare, v};

fn member(id: &str, step: Step, wait: bool) -> Deal {
    let mut d = new_deal(id, "arb_dex", Some(arb_chain()));
    d.step = step;
    d.dex_account = Some(DexAccountId("w489".into()));
    d.group = Some(Box::new(DealGroup {
        id: "A".into(),
        wait: wait.then(|| (v("arb_dex"), Decimal::ONE)),
        ..Default::default()
    }));
    d
}

fn due(d: &Deal) -> Decimal {
    let wait = d.group.as_ref().and_then(|g| g.wait.as_ref());
    let mut sum = wait.map_or(Decimal::ZERO, |w| w.1);
    for p in arb::core::cash_return_parts::all(d) {
        if let arb::core::cash_return_state::UsdtReturn::Pending { amount, .. } = p {
            sum += *amount;
        }
    }
    sum
}

#[tokio::test]
async fn ledger_between_bearer_and_copies_saves() {
    let core = bare("net-chain-489-flush-mid").await;
    let arb = v("arb_dex");
    let mut a = member("A", Step::Closed, true);
    arb::core::ledger::save(&core, &a).await;
    let b = member("B", Step::Selling, false);
    arb::core::ledger::save(&core, &b).await;
    let ride = Ride { deal_id: "B".into(), buy_on: v("bingx"), sell_on: arb.clone(), buy_cash: Default::default(), sell_cash: Default::default(), group: Some("A".into()) };
    core.inner.rides.lock().unwrap().insert(CoinKey::of(&b.direction.asset), vec![ride]);
    arb::core::coin_group::after_close(&core, &mut a).await;
    let mut b = member("B", Step::Closed, true);
    arb::core::ledger::save(&core, &b).await;
    // Подписчик: ждёт первого ledger::save внутри общего возврата и читает учёт памяти в этот момент.
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let watcher = {
        let core = core.clone();
        let arb = arb.clone();
        tokio::spawn(async move {
            let woke = core.inner.coin_wake.notified();
            ready_tx.send(()).unwrap();
            woke.await;
            let deals = core.inner.deals.lock().unwrap();
            (holds_net(&deals["A"], &arb), due(&deals["A"]), due(&deals["B"]))
        })
    };
    ready_rx.await.unwrap();
    arb::core::coin_group::after_close(&core, &mut b).await;
    let (held, a_due, b_due) = watcher.await.unwrap();
    assert!(held, "держатель сети площадки возврата не пропал");
    assert_eq!(a_due, Decimal::TWO, "у носителя — вся сумма");
    assert_eq!(a_due + b_due, Decimal::TWO, "сумма между сохранениями не задвоена");
}
