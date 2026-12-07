//! Регрессии двух расчётных кругов IMO на записанных путях Base → MEXC от 02.12.2026.
use super::{Decimal, Leg, Path, Side, core, dec, ioc, mandate, miss, returned};

#[tokio::test]
async fn imo_credited_but_free_shortage_retries_then_offers_manual_control() {
    let core = core().await;
    let p: Path = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/20261202105429188IMO.json"
    ))
    .unwrap();
    let journal: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/balance.json"
    ))
    .unwrap();
    let message = journal["message"].as_str().unwrap();
    let required = dec(message
        .split("требуется ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap());
    let free = dec(message.split("свободно ").nth(1).unwrap());
    let budget = p.movement.as_ref().unwrap().credit.amount;
    let m = p.market.as_ref().unwrap();
    let limit = match &p.plan.leg {
        Leg::Return { minimum_price, .. } => *minimum_price,
        _ => unreachable!(),
    };
    super::super::settlement_recovery::save(&core.inner.deps.db, &p, None)
        .await
        .unwrap();
    let e = super::super::settlement_cash::require_free(
        &m.cex.0,
        m.cex_symbol(),
        required,
        budget,
        free,
        Some(Decimal::ZERO),
    )
    .unwrap_err();
    assert!(
        returned(&core, m, &p.plan, Err(e.clone()), limit, false)
            .await
            .is_err()
    );
    let mark = returned(&core, m, &p.plan, Err(e), limit, true)
        .await
        .unwrap()
        .miss
        .unwrap();
    assert_eq!(mark.usdc, budget);
    let deal = super::super::settlement_close_tests::open(&core, &mandate());
    let card = super::super::settlement_convert_record::record(&deal, &mark, mark.why.clone());
    assert!(card.text.contains("Зачислено по депозиту"));

    assert!(mark.why.contains("0.007506000000000107") && mark.why.contains("ордер не ставился"));
    assert!(
        returned(
            &core,
            m,
            &p.plan,
            Err("Неизвестный исход IOC".into()),
            limit,
            true
        )
        .await
        .is_err()
    );
    assert!(
        super::super::settlement_cash::require_free(
            &m.cex.0,
            m.cex_symbol(),
            required,
            budget,
            budget,
            Some(Decimal::ZERO)
        )
        .is_ok()
    );
}

#[tokio::test]
async fn imo_alternative_close_requires_durable_ioc_to_be_applied() {
    use super::super::settlement_convert_manual::{What, guard_alternative};
    use crate::gateway::{pending::PendingRef, settlement_intent as intent};
    let core = core().await;
    let p: Path = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/20261202102438058IMO.json"
    ))
    .unwrap();
    let m = p.market.as_ref().unwrap();
    let mut miss = miss("139.613798");
    miss.market_n = 1;
    let base = p.plan.deal.as_str();
    let db = &core.inner.deps.db;
    let mut fill = ioc(m, "139.61", "100", "100.12");
    let id = format!("{base}m1");
    fill.trade.request.deal_id = id.clone();
    let key = serde_json::to_string(&("order", &id, &m.cex, Side::Sell, m)).unwrap();
    let lookup = PendingRef::order("USDCUSDT", &id, fill.trade.request.qty);
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Keep)
            .await
            .is_ok()
    );
    intent::scope(
        db,
        &key,
        intent::Request::Order(Box::new(fill.trade.request.clone())),
        intent::before_send(&lookup),
    )
    .await
    .unwrap();
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Keep)
            .await
            .is_err()
    );
    let old = intent::load(db, &key).await.unwrap().unwrap();
    intent::confirm(db, &key, &old, intent::Outcome::Order(Box::new(fill)))
        .await
        .unwrap();
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Manual("100".into()))
            .await
            .is_err()
    );
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Market)
            .await
            .is_ok()
    );
    miss.applied_n = 1;
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Keep)
            .await
            .is_ok()
    );
    // Старый формат ключа без рынка: даже исходный подписанный client ID нельзя молча закрыть альтернативной кнопкой.
    let legacy = serde_json::to_string(&("order", &id, &m.cex, Side::Sell)).unwrap();
    let req = ioc(m, "139.61", "0", "0").trade.request;
    intent::scope(
        db,
        &legacy,
        intent::Request::Order(Box::new(req)),
        intent::before_send(&lookup),
    )
    .await
    .unwrap();
    miss.applied_n = 0;
    assert!(
        guard_alternative(&core, m, base, &miss, &What::Keep)
            .await
            .unwrap_err()
            .contains("без сохранённого рынка")
    );
    assert!(
        super::super::settlement_effect::previous_order(db, m, &id, &m.cex, Side::Sell)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn recorded_imo_manual_exit_restores_original_guard_and_rejects_changed_binding() {
    use super::super::{
        cash_order_test_venue::Spot,
        engine::wr,
        settlement_accounts::{Accounts, guard},
    };
    use crate::gateway::contract::VenueKind;
    use std::sync::Arc;
    let core = core().await;
    let path: Path = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/20261202102438058IMO.json"
    ))
    .unwrap();
    let m = path.market.unwrap();
    let mut plan = mandate();
    plan.direction = path.plan.direction;
    plan.wallet = path.plan.wallet;
    plan.target_cex = "IMO".into();
    plan.target_dex = "IMO".into();
    plan.market = m.clone();
    let gw = &core.inner.deps.gw;
    for id in ["mexc", "base_dex"] {
        gw.register(Arc::new(Spot {
            id,
            ..Spot::default()
        }))
        .await;
    }
    *wr(&core.inner.kinds) = vec![
        (m.cex.clone(), VenueKind::Cex),
        (m.dex.clone(), VenueKind::Dex),
    ];
    let mapping = core.inner.deps.settings.accounts();
    mapping
        .add("w2", "test w2", "test.key", "base:2", "test")
        .await
        .unwrap();
    mapping.map_set("mexc", Some("w2"), "test").await.unwrap();
    let current = Accounts::read(&core, &m, &plan.wallet).await.unwrap();
    plan.accounts = current.binding();
    assert!(
        guard()()
            .unwrap_err()
            .contains("требуется сохранённая привязка")
    );
    let checked = || async {
        guard()()?;
        Ok(())
    };
    Accounts::resume_exit(&core, &plan, checked())
        .await
        .unwrap();
    current
        .run_part(&core, &plan.accounts, checked())
        .await
        .unwrap();
    mapping.map_set("mexc", None, "test").await.unwrap();
    assert!(
        Accounts::resume_exit(&core, &plan, checked())
            .await
            .unwrap_err()
            .contains("кошелёк")
    );
    plan.accounts =
        serde_json::from_value(serde_json::json!({"wallet":"old","cex":"different"})).unwrap();
    let observed = std::cell::Cell::new(false);
    let result = Accounts::resume_exit(&core, &plan, async {
        observed.set(true);
        Ok(())
    })
    .await;
    assert!(result.is_err() && !observed.get());
}

#[tokio::test]
async fn confirmed_imo_ioc_survives_failed_deal_checkpoint_without_double_credit() {
    use super::super::{
        engine::lk,
        settlement_convert_manual::apply_fill,
        settlement_convert_miss::{MARK, marked},
    };
    let (core, id) = super::halted().await;
    let p: Path = serde_json::from_str(include_str!(
        "../../tests/data/imo_settlement_2026-12-02/20261202102438058IMO.json"
    ))
    .unwrap();
    let m = p.market.unwrap();
    let mut deal = lk(&core.inner.deals)[&id].clone();
    let mut pending = miss("139.613798");
    pending.market_n = 1;
    deal.plan[MARK] = serde_json::to_value(&pending).unwrap();
    super::super::ledger::save(&core, &deal).await;
    let gross = ioc(&m, "139.61", "30", "30.12");
    let fill = super::super::settlement_cash::cash(&m, &gross, pending.usdc).unwrap();
    let db = &core.inner.deps.db;
    db.ledger().write(|c|c.execute_batch("CREATE TRIGGER test_fail_imo BEFORE UPDATE ON core_state WHEN NEW.kind='deal' BEGIN SELECT RAISE(ABORT,'test checkpoint failure'); END")).await.unwrap();
    assert!(
        Box::pin(apply_fill(
            &core,
            deal.clone(),
            &m,
            pending.clone(),
            &fill,
            "test"
        ))
        .await
        .unwrap_err()
        .contains("test checkpoint failure")
    );
    let before = lk(&core.inner.deals)[&id].clone();
    assert_eq!(before.proceeds, deal.proceeds);
    assert_eq!(marked(&before).unwrap().applied_n, 0);
    db.ledger()
        .write(|c| c.execute_batch("DROP TRIGGER test_fail_imo"))
        .await
        .unwrap();
    Box::pin(apply_fill(&core, before, &m, pending, &fill, "reconcile"))
        .await
        .unwrap();
    Box::pin(super::super::ledger_load::load(&core)).await;
    let repaired = lk(&core.inner.deals)[&id].clone();
    assert_eq!(repaired.proceeds, deal.proceeds + dec("30.12"));
    let applied = marked(&repaired).unwrap();
    assert_eq!(
        (applied.market_n, applied.applied_n, applied.usdc),
        (1, 1, dec("109.613798"))
    );
}
