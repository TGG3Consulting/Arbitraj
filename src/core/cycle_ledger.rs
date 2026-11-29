//! Файл: core/cycle_ledger.rs
//! Что делает: курсы цикла DEX ↔ DEX — в единице учёта (решение арбитра 29.11.2026, аудит USDT/USDC). Адаптер даёт
//! курсы цикла (CycleQuote/CycleTradeResult: base_usdt, bnb_usdt) в монете кассы своей сети — venue.quote_asset
//! площадки цикла (на Base — USDC: venues/bsc_dex/tokens.rs usdt берёт расчётный контракт площадки). Ядро переводит их в
//! USDT курсом конверсии денежного круга (ledger_rate.rs: стакан USDC/USDT биржи круга, sell_within с комиссией) — тогда
//! бюджет money.*, порог dex_dex.min_profit_usd, граница minOut и учёт сделки (вложено, выручка, газ) — в USDT.
//! Монета кассы = единица учёта (BSC) — курс 1 без запросов, поведение прежнее. Курса нет — плана нет (цикл остаётся
//! сигналом с причиной «курс … неизвестен»): биржа нужна только для пересчёта денег, не для исполнения.
//! Остаётся у адаптера: повторная проверка порога после симуляции (venues/bsc_dex/exec/cycle_steps.rs net_amount)
//! делит dex_dex.min_profit_usd на свой курс в монете кассы — разница с ядром (1 − курс) × порог.
//! Кто вызывает: core/cycle_plan.rs, core/cycle_curve.rs, core/cycle_fact.rs.
//! От чего зависит: ledger_rate.rs.
//! Настройки: нет своих (venue.quote_asset читает ledger_rate).

use rust_decimal::Decimal;

use super::deal::Deal;
use super::engine::Core;
use super::types::{CycleQuote, VenueId};

/// Ключ курса в плане сделки цикла (Deal.plan; нет — сделка до решения: курс 1).
pub const PLAN_KEY: &str = "ledger_rate";

/// Что делает: курс монеты кассы площадки цикла к единице учёта. Принимает: ядро, площадку, сумму в монете кассы
/// (размер конверсии). Возвращает: USDT за единицу (1 — касса в USDT). Ошибки: «курс X→USDT неизвестен: …» с припиской,
/// что цикл без курса не исполняется.
pub async fn rate(core: &Core, venue: &VenueId, amount: Decimal) -> Result<Decimal, String> {
    super::ledger_rate::rate(core, venue, amount)
        .await
        .map_err(|e| format!("{e} — цикл без курса денег не исполняется (только сигнал)"))
}

/// Что делает: курсы расчёта цикла адаптера → в единице учёта. Принимает: расчёт, курс. Ошибок нет.
pub fn apply(q: &mut CycleQuote, rate: Decimal) {
    q.base_usdt *= rate;
    q.bnb_usdt *= rate;
}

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
