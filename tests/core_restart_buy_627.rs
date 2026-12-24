//! Файл: tests/core_restart_buy_627.rs
//! Что делает: решение 627 — покупка Ethereum, прерванная перезапуском (core/restart_buy.rs): доказанный невход бандла закрывает
//! сделку без человека; вошедшая покупка, обычная «не вошла» и покупка площадки без закрытого пути уходят человеку, как раньше.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{sold_587_common, replay_587_common}. Записи — живая PIT.

mod replay_587_common;
mod sold_587_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::ledger::{load, save};
use arb::gateway::contract::VenueKind;
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::gateway::pending::PendingRef;
use arb::settings::value::Scope;
use replay_587_common::orders::{Order, dex_unknown, request};
use replay_587_common::{Replay, Tape};
use serde_json::json;
use sold_587_common::base::{dir, start_with};
use sold_587_common::{d, deal, pit, v, wait_deal};

/// Ядро с площадкой `venue` и прерванной покупкой `id`; площадка отвечает на вопрос об исходе `reply`.
async fn restarted(id: &str, venue: &str, reply: GatewayError) -> (Core, Replay, Deal) {
    let set = vec![
        ("risk.outcome_poll_s", Scope::Global, json!(1)),
        ("risk.outcome_max_s", Scope::Global, json!(3)),
        ("channel.enabled", Scope::Channel("eth_titan".into()), json!(true)),
    ];
    let (core, _) = start_with(&dir(&format!("f627{id}")), None, set).await;
    let mut x = pit(id);
    (x.direction.buy_on, x.at, x.step) = (v(venue), v(venue), Step::Buying);
    (x.dex_account, x.buy, x.qty, x.proceeds) = (None, None, d("0"), d("0"));
    x.sells.clear();
    let asked = (request(id, &v(venue), &x.direction.asset, d("1")), PendingRef::default());
    let tape = Tape { orders: std::sync::Mutex::new([Order::says(Err(reply))].into()), pending: Some(asked).into(), ..Default::default() };
    let dex = Replay::new(venue, VenueKind::Dex, tape);
    core.inner.deps.gw.register(Arc::new(dex.clone())).await;
    save(&core, &x).await;
    // База записана — как после перезапуска, сделки читаются из неё.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    load(&core).await;
    let end = wait_deal(&core, id, |x| x.step == Step::Closed || x.timeline.iter().any(|(_, t)| t.contains("проверьте"))).await;
    (core, dex, end)
}

/// «Не вошла» с фактом транзакции; `proven` — бандл истёк, невход доказан.
fn missed(proven: bool) -> GatewayError {
    let mut tx = *dex_unknown().tx.unwrap();
    tx.outcome = arb::core::types::TxOutcome::NotIncluded;
    let e = GatewayError::new(ErrorCode::TxNotIncluded, None, "закрытая транзакция не вошла").with_tx(tx);
    if proven { e.expired() } else { e }
}

#[tokio::test]
async fn proven_miss_closes_the_deal_without_a_human() {
    let (core, dex, end) = restarted("r1PIT", "eth_dex", missed(true)).await;
    assert_eq!(end.step, Step::Closed, "{:?}", deal(&core, "r1PIT").timeline);
    assert_eq!(dex.asked(), 1);
}

#[tokio::test]
async fn unproven_miss_goes_to_a_human() {
    let (_, dex, end) = restarted("r2PIT", "eth_dex", missed(false)).await;
    assert_eq!((end.step, dex.asked()), (Step::Halted, 1));
}

/// Нет закрытого пути (другая сеть) — как до решения 627: площадку не спрашивают.
#[tokio::test]
async fn other_networks_go_to_a_human_at_once() {
    let (_, dex, end) = restarted("r3PIT", "bsc_dex", missed(true)).await;
    assert_eq!((end.step, dex.asked()), (Step::Halted, 0));
}
