//! Файл: core/closed_flow_tests.rs
//! Что проверяет: решение 670 — закрытая продажа рабочим путём ядра (sell.rs) на площадке closed_test_venue.rs, сделки — запись
//! (dexdex_flash_tests.rs dos) с другими id:
//! - три сделки одной монеты, первая не входит: две другие продаются, пока она повторяется, и продаётся сама; «монета застряла» нет;
//! - человек забирает продажу, которая ждёт строителя: монета у него, продаж больше нет;
//! - прежняя попытка вошла после перестройки цепи: на кошельке пусто, а выручка — в сделке.
//!
//! Продолжение — closed_repeat_tests.rs.
//!
//! Кто вызывает: cargo test. От чего зависит: closed_wait.rs, closed_late.rs, closed_take.rs, sell.rs, test_core.rs. Настройки: числа теста.

use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::B256;
use rust_decimal::Decimal;
use serde_json::json;

use super::closed_test_venue::Dex;
use super::deal::{Deal, Step};
use super::dexdex_flash_tests::{core, dos};
use super::engine::{Core, lk, wr};
use super::stack_depth::on_worker;
use super::{closed_take, ledger, remain_fact, sell};
use crate::core::types::{DexAccountId, Side, TradeRequest, VenueId};
use crate::gateway::closed_past::{self, Past};
use crate::gateway::closed_sale;
use crate::gateway::contract::VenueKind;
use crate::gateway::pending::PendingRef;
use crate::settings::scope::Scope;

fn eth() -> VenueId {
    VenueId("eth_dex".into())
}

/// Сделка записи перед продажей на eth_dex.
pub(super) fn selling(id: &str) -> Deal {
    let mut d = dos();
    (d.id, d.at, d.step) = (id.into(), eth(), Step::Selling);
    d.direction.sell_on = eth();
    d.dex_account = Some(DexAccountId("w1".into()));
    (d.qty, d.proceeds) = (Decimal::from(1_000), Decimal::ZERO);
    d.sells.clear();
    d
}

/// Ядро с площадкой стенда: цена 1 — продажа прибыльна.
pub(super) async fn stand(tag: &str) -> (Core, Dex) {
    let core = core(tag).await;
    let dex = Dex::default();
    {
        let mut s = dex.0.lock().unwrap();
        (s.price, s.coin) = (Decimal::ONE, Decimal::from(3_000));
    }
    core.inner.deps.gw.register(Arc::new(dex.clone())).await;
    let kinds = [(eth(), VenueKind::Dex), (VenueId("mexc".into()), VenueKind::Cex)];
    *wr(&core.inner.kinds) = kinds.into_iter().collect();
    for (name, v) in [("venue.quote_asset", json!("USDT")), ("exec.dex_slippage_pct", json!("0.5"))] {
        core.inner.deps.settings.set(name, Scope::Venue("eth_dex".into()), Some(v), "тест").await.unwrap();
    }
    (core, dex)
}

pub(super) fn deal(core: &Core, id: &str) -> Deal {
    lk(&core.inner.deals).get(id).cloned().unwrap()
}

#[test]
fn a_sale_that_misses_does_not_hold_the_other_deals_of_the_coin() {
    on_worker(async {
        let (core, dex) = stand("flow670-three").await;
        let ids = ["д670-первая", "д670-вторая", "д670-третья"];
        dex.0.lock().unwrap().misses.insert(ids[0].into(), 4);
        let mut jobs = Vec::new();
        for id in ids {
            let d = selling(id);
            ledger::save(&core, &d).await;
            let c = core.clone();
            jobs.push(tokio::spawn(async move { sell::sell_or_stuck(&c, d).await }));
            // Первая берёт ход первой.
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        for j in jobs {
            tokio::time::timeout(Duration::from_secs(30), j).await.expect("продажа закончилась").unwrap();
        }
        let sales = dex.0.lock().unwrap().sales.clone();
        let filled: Vec<&str> = sales.iter().filter(|s| s.1).map(|s| s.0.as_str()).collect();
        assert_eq!((filled.len(), filled[2]), (3, ids[0]), "две другие проданы, пока первая не входила: {sales:?}");
        assert_eq!(sales.iter().filter(|s| s.0 == ids[0]).count(), 5);
        for id in ids {
            let d = deal(&core, id);
            assert_eq!((d.sells.len(), d.qty), (1, Decimal::ZERO), "{id}: {:?}", d.timeline);
            assert!(!d.timeline.iter().any(|(_, t)| t.contains("Застрявшая монета")), "{id}: {:?}", d.timeline);
        }
    });
}

#[test]
fn a_human_takes_a_sale_that_waits_for_a_builder() {
    on_worker(async {
        let (core, dex) = stand("flow670-take").await;
        let d = selling("д670-забрать-ждёт");
        let id = d.id.clone();
        ledger::save(&core, &d).await;
        assert!(closed_take::take(&core, &id, "Т").is_err(), "продажа ещё не идёт");
        // Как адаптер: строителя нет — продажа вернулась ядру.
        let busy = closed_sale::start(&id);
        closed_sale::hand(&id, closed_sale::Why::NoBuilder);
        drop(busy);
        let why = closed_sale::take(&id).unwrap();
        let c = core.clone();
        let job = tokio::spawn(async move {
            let e = super::op_error::OpError::from("строителя нет".to_string());
            super::closed_wait::sale(&c, d, &e, "выгодно", why).await
        });
        for _ in 0..500 {
            if deal(&core, &id).builder_wait {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let said = closed_take::take(&core, &id, "Т").unwrap();
        assert!(said.contains("ваш"), "{said}");
        tokio::time::timeout(Duration::from_secs(10), job).await.expect("ожидание кончилось").unwrap();
        assert_eq!(deal(&core, &id).step, Step::TakenOver);
        let held: Vec<Decimal> = lk(&core.inner.holdings).values().filter(|(h, _)| h.deal_id == id).map(|(h, _)| h.qty).collect();
        assert_eq!(held, [Decimal::from(1_000)]);
        assert!(dex.0.lock().unwrap().sales.is_empty(), "бот её не продавал");
        assert!(closed_take::take(&core, &id, "Т").is_err());
    });
}

#[test]
fn a_late_sale_is_counted_instead_of_an_empty_wallet() {
    on_worker(async {
        let (core, dex) = stand("flow670-late").await;
        let mut d = selling("д670-поздняя");
        ledger::save(&core, &d).await;
        {
            let mut s = dex.0.lock().unwrap();
            (s.coin, s.landed) = (Decimal::ZERO, true);
        }
        earlier(&d);
        assert!(!remain_fact::reconcile(&core, &mut d).await, "сделку дальше ведёт засчитанная продажа");
        let d = deal(&core, &d.id);
        assert_eq!((d.sells.len(), d.qty, d.proceeds), (1, Decimal::ZERO, Decimal::from(1_000)), "{:?}", d.timeline);
        assert!(closed_past::past(&d.id).is_empty());
    });
}

/// Невошедшая попытка сделки: вся её монета на её площадке.
pub(super) fn earlier(d: &Deal) {
    let req = TradeRequest {
        venue: eth(),
        asset: d.held_asset().clone(),
        side: Side::Sell,
        qty: d.qty,
        worst_price: crate::core::types::OwnPx::for_test(Decimal::ONE),
        deal_id: d.id.clone(),
        route: None,
        exit_position: true,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    };
    closed_past::remember(&d.id, Past { hash: B256::repeat_byte(6), nonce: 7, req, pend: PendingRef::default() });
}
