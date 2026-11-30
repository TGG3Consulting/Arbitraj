//! Файл: core/settlement_stuck_sell_tests.rs
//! Что делает: проверки решения владельца 30.11.2026 «как на BSC» (settlement_stuck.rs, п. 2): монета круга зачислена
//! на площадку продажи, продажа круга не состоялась — позиция id+«s» и первая продажа обычной сделки
//! (sell::sell_or_stuck), круг закрыт итогом 0; своя продажа круга в пути (запись целевого ордера без итога) — ничего
//! не передаётся, проход повторится (двойной продажи нет).
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (ядро на временной базе, поручение), settlement_stuck.rs,
//! settlement_target.rs (settled), gateway/settlement_intent.rs.
use super::deal::{Deal, Step};
use super::engine::lk;
use super::settlement_close_tests::{core, dec, mandate, open, step_row};
use super::settlement_cycle::Mandate;
use super::types::{Side, TradeRequest};
use crate::gateway::settlement_intent::{Entry, Request};

/// Монета зачислена на площадку продажи (base_dex): 10 монет, вложено 20, продаж нет.
async fn credited(core: &super::Core, p: &Mandate) -> Deal {
    let mut deal = open(core, p);
    let id = deal.id.clone();
    step_row(
        core,
        format!("[\"target-order\",\"{id}\",\"w1\",\"bingx\"]"),
    )
    .await;
    deal.step = Step::Selling;
    deal.at = p.direction.sell_on.clone();
    deal.qty = dec("10");
    deal.invested = dec("20");
    super::ledger::save(core, &deal).await;
    deal
}

#[tokio::test]
async fn unsold_coin_on_sell_venue_goes_to_bsc_first_sale() {
    let core = core().await;
    let p = mandate();
    let mut deal = credited(&core, &p).await;
    let id = deal.id.clone();
    super::settlement_stuck::mark(&mut deal, "продажа круга не состоялась");
    let take = super::settlement_stuck::take(&core, &mut deal, &p, "x", (false, false));
    let done = tokio::time::timeout(std::time::Duration::from_secs(120), take)
        .await
        .expect("передача монеты в обычную продажу не закончилась");
    assert!(
        done,
        "монета на площадке продажи без своей продажи — передача"
    );
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(
        (d.step, d.qty, d.invested),
        (Step::Closed, dec("0"), dec("0"))
    );
    let c = lk(&core.inner.deals)
        .get(&format!("{id}s"))
        .cloned()
        .unwrap();
    assert_eq!((c.qty, c.invested), (dec("10"), dec("20")));
    assert_eq!(c.at, p.direction.sell_on);
    // Первая продажа обычной сделки отработала (в тестовом реестре площадок нет — котировки нет, режим не задан).
    assert_ne!(c.step, Step::Selling);
}

#[tokio::test]
async fn own_sale_in_flight_is_not_handed_over() {
    let core = core().await;
    let p = mandate();
    let mut deal = credited(&core, &p).await;
    // Запись целевого ордера продажи без итога (тот же ключ, что settlement_target.rs key) — продажа в пути.
    let m = &p.market;
    let v = &p.direction.sell_on;
    let key =
        serde_json::to_string(&("target-order", &deal.id, &p.wallet, v, Side::Sell, m)).unwrap();
    let req = TradeRequest {
        venue: v.clone(),
        asset: p.direction.asset.clone(),
        side: Side::Sell,
        qty: dec("10"),
        worst_price: dec("2"),
        deal_id: deal.id.clone(),
        route: None,
        exit_position: false,
        remeasure: None,
    };
    let entry = Entry::prepared(
        Request::Order(Box::new(req)),
        crate::gateway::pending::PendingRef::withdraw("0xab"),
    );
    let body = serde_json::to_string(&entry).unwrap();
    core.inner
        .deps
        .db
        .ledger()
        .write(move |c| {
            c.execute(
                "INSERT INTO core_state(kind,id,body,updated_at) VALUES ('settlement_action',?1,?2,'t')",
                [key, body],
            )
        })
        .await
        .unwrap();
    super::settlement_stuck::mark(&mut deal, "продажа круга не состоялась");
    assert!(!super::settlement_stuck::take(&core, &mut deal, &p, "x", (false, false)).await);
    assert_eq!(deal.step, Step::Selling);
    assert!(
        lk(&core.inner.deals)
            .get(&format!("{}s", deal.id))
            .is_none()
    );
}
