//! Регрессия расчётного круга IMO на записанном пути Base → MEXC от 02.12.2026: разбор отказа по свободному остатку
//! (settlement_convert_miss::returned). Проверки кнопок «Ручного управления» конверсии удалены вместе с ним
//! (решение 03.12.2026, шаг 4, часть 1).
use super::{Decimal, Leg, Path, core, dec, returned};

#[tokio::test]
async fn imo_credited_but_free_shortage_retries_then_marks_miss() {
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
    assert!(mark.why.contains(super::super::settlement_cash::FREE_MISS));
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
