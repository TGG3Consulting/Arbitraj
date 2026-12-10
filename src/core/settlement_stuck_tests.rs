//! Файл: core/settlement_stuck_tests.rs
//! Что делает: проверки settlement_stuck.rs и архива отказа вывода (живые GPS, KOR 29.11.2026):
//! монета куплена и лежит на бирже покупки, вывода нет — круг закрыт итогом 0, монета целиком — в обычной позиции
//! id+«s» (продажа здесь, как BSC «перевод не состоялся»); повторы не исчерпаны и проход не отметил безнадёжность —
//! ничего; отмечен — передача сразу; однозначный отказ POST вывода закрыт в архив под своим ID биржи (requestId) —
//! живой записи вывода нет, отказ виден (refused_withdrawal).
//! Кто вызывает: cargo test.
//! От чего зависит: settlement_close_tests.rs (ядро на временной базе, поручение), settlement_stuck.rs,
//! settlement_withdrawal.rs, gateway/settlement_intent.rs.
use super::deal::{Deal, Step};
use super::engine::lk;
use super::settlement_close_tests::{core, dec, mandate, open, step_row};
use super::settlement_cycle::{FIELD, Mandate};
use crate::gateway::settlement_intent::{self as log, Entry, Request};

/// Сделка круга после покупки на бирже: 10 монет на bingx, вложено 20, вывода нет (запись целевого ордера есть).
async fn bought(core: &super::Core, p: &Mandate) -> Deal {
    let mut deal = open(core, p);
    let id = deal.id.clone();
    step_row(
        core,
        format!("[\"target-order\",\"{id}\",\"w1\",\"bingx\"]"),
    )
    .await;
    deal.step = Step::Transfer;
    deal.at = p.direction.buy_on.clone();
    deal.qty = dec("10");
    deal.invested = dec("20");
    super::ledger::save(core, &deal).await;
    deal
}

#[tokio::test]
async fn coin_on_buy_venue_goes_to_stuck_position() {
    let core = core().await;
    let p = mandate();
    let mut deal = bought(&core, &p).await;
    // План круга — как у живого LINGO 07.12.2026 (+0.79): переходит в позицию, круг без выручки карточку не шлёт.
    deal.plan_profit_usd = dec("0.79");
    let id = deal.id.clone();
    // Повторы не заданы (как «исчерпаны»): отказ прохода — передача монеты.
    super::settlement_run::follow(&core, deal, &p)
        .await
        .unwrap();
    let d = lk(&core.inner.deals).get(&id).cloned().unwrap();
    assert_eq!(d.step, Step::Closed);
    assert_eq!((d.qty, d.invested), (dec("0"), dec("0")));
    assert_eq!(d.result_usd, Some(dec("0")));
    // Решение 505: одна сделка — одна карточка (карточку даёт позиция).
    assert!(super::settlement_rest::card_in_child(&d));
    assert_eq!(d.plan_profit_usd, dec("0"));
    let c = lk(&core.inner.deals)
        .get(&format!("{id}s"))
        .cloned()
        .unwrap();
    assert_eq!((c.qty, c.invested), (dec("10"), dec("20")));
    assert_eq!(c.plan_profit_usd, dec("0.79"));
    assert!(!super::settlement_rest::card_in_child(&c));
    assert_eq!(c.at, p.direction.buy_on);
    assert!(c.plan.get(FIELD).is_none());
    // Продажа здесь отработала (в тестовом реестре площадок нет — баланс не прочитан: остановка, решает человек).
    assert_ne!(c.step, Step::Selling);
}

#[tokio::test]
async fn retries_left_keep_cycle_unless_marked() {
    let core = core().await;
    let p = mandate();
    let mut deal = bought(&core, &p).await;
    assert!(!super::settlement_stuck::take(&core, &mut deal, &p, "x", (false, false)).await);
    assert_eq!(deal.step, Step::Transfer);
    super::settlement_stuck::mark(&mut deal, "вывод отклонён площадкой");
    assert!(super::settlement_stuck::take(&core, &mut deal, &p, "x", (false, false)).await);
    assert_eq!(deal.step, Step::Closed);
}

#[tokio::test]
async fn refused_withdrawal_is_archived_by_request_id() {
    let core = core().await;
    let p = mandate();
    let (m, d) = (&p.market, &p.direction);
    let id = "20261129KOR";
    let req = crate::core::types::WithdrawRequest {
        venue: d.buy_on.clone(),
        asset: d.asset.clone(),
        network: "BASE".into(),
        address: "0xa9c3".into(),
        amount: dec("1"),
        deal_id: id.into(),
    };
    // Тот же ключ, что settlement_withdrawal.rs withdrawal_key.
    let acc = Some(&p.wallet);
    let key = serde_json::to_string(&("withdraw", id, &d.buy_on, &d.sell_on, acc, m)).unwrap();
    let entry = Entry::prepared(
        Request::Withdrawal(Box::new(req)),
        crate::gateway::pending::PendingRef::withdraw("w123KOR"),
    );
    let (k, body) = (key.clone(), serde_json::to_string(&entry).unwrap());
    core.inner
        .deps
        .db
        .ledger()
        .write(move |c| {
            c.execute(
                "INSERT INTO core_state(kind,id,body,updated_at) VALUES ('settlement_action',?1,?2,'t')",
                [k, body],
            )
        })
        .await
        .unwrap();
    let db = &core.inner.deps.db;
    let live =
        || super::settlement_effect::previous_withdrawal(db, m, id, &d.buy_on, &d.sell_on, acc);
    assert!(live().await.unwrap().is_some());
    assert!(log::load(db, &key).await.unwrap().is_some());
    // Тот же путь, что отказ после принятия (Д2) и отказ POST (refused): запись закрывается под своим requestId.
    let why = "Bybit, код 131002".to_string();
    let text =
        super::settlement_effect::close_refused(db, (m, id), (&d.buy_on, &d.sell_on), acc, why)
            .await;
    assert_eq!(text, "Bybit, код 131002");
    assert!(live().await.unwrap().is_none());
    let refused =
        super::settlement_effect::refused_withdrawal(db, m, id, &d.buy_on, &d.sell_on, acc);
    assert!(refused.await.unwrap());
}
