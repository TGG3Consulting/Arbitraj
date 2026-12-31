//! Файл: core/cycle_ledger.rs
//! Что делает: курс цикла DEX ↔ DEX в плане сделки (ключ "ledger_rate"). Решение 516 (шаг 4, часть 2 удаления денежного
//! круга): курса USDC↔USDT больше нет — валюта сети и есть единица её учёта, план новой сделки пишет курс 1
//! (cycle_plan.rs; поле остаётся — решение 517 п. 9). Старые сделки цикла Base с курсом конверсии круга в плане
//! читаются как записаны (of_deal: учёт факта cycle_fact.rs, report/deal_replay.rs).
//! Кто вызывает: core/cycle_plan.rs, core/cycle_fact.rs, report/deal_replay.rs.
//! От чего зависит: deal.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::deal::Deal;

/// Ключ курса в плане сделки цикла (Deal.plan; нет — сделка до решения: курс 1).
pub const PLAN_KEY: &str = "ledger_rate";

/// Что делает: курс из плана сделки цикла (записан cycle_plan.rs). Принимает: сделку. Возвращает: курс; нет в плане
/// (сделка до решения, BSC) — 1. Ошибок нет.
pub fn of_deal(deal: &Deal) -> Decimal {
    deal.plan
        .get(PLAN_KEY)
        .and_then(|v| serde_json::from_value::<Decimal>(v.clone()).ok())
        .filter(|r| *r > Decimal::ZERO)
        .unwrap_or(Decimal::ONE)
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;
    use serde_json::json;

    use super::{PLAN_KEY, of_deal};
    use crate::core::deal::Deal;
    use crate::core::types::{Asset, Direction, VenueId};

    fn deal(plan: serde_json::Value) -> Deal {
        let v = VenueId("base_dex".into());
        let d = Direction {
            asset: Asset {
                chain: None,
                ticker: "USDC".into(),
                contract: None,
            },
            buy_on: v.clone(),
            sell_on: v,
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        };
        Deal::new("c1".into(), d, plan, Decimal::ZERO)
    }

    #[test]
    fn plan_rate_is_read_and_missing_rate_is_identity() {
        assert_eq!(PLAN_KEY, "ledger_rate");
        assert_eq!(of_deal(&deal(json!({}))), Decimal::ONE);
        let r = Decimal::new(9998, 4);
        assert_eq!(of_deal(&deal(json!({ "ledger_rate": r }))), r);
        assert_eq!(of_deal(&deal(json!({ "ledger_rate": 0 }))), Decimal::ONE);
    }
}
