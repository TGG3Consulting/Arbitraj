//! Immutable admission of the swap currently being submitted. Never inherited by
//! background maintenance, approvals or independent recoveries.
use rust_decimal::Decimal;
use std::future::Future;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub enum Gross {
    Buy { cost: Decimal, min_pct: Decimal },
    /// Выручка плана — в валюте сети, как и весь бюджет; `rate` — сколько её стоит единица выхода обмена (решение 770: продажа на DEX за валюту
    /// возврата R; за валюту сети — 1).
    Sell { proceeds: Decimal, rate: Decimal },
}

#[derive(Debug, Clone, Copy)]
pub struct ProfitBudget {
    pub profit_usdt: Decimal,
    pub min_usdt: Decimal,
    pub planned_gross: Option<Gross>,
    pub native_usdt: Option<Decimal>,
    /// Maximum spend covered by this price level. Cycle rates have their own admission.
    pub rate_capacity_usdt: Option<Decimal>,
    pub expires: Instant,
}

impl ProfitBudget {
    /// Update both the numerator and the investment basis of the profit floor.
    pub fn after_buy(mut self, paid: Decimal) -> Option<Self> {
        let Gross::Buy { cost, min_pct } = self.planned_gross? else { return None; };
        let extra = paid.checked_sub(cost)?.max(Decimal::ZERO);
        // Решение 591: под границей по порогу — и затраты в монете, и прибыль на минимуме выхода; иначе — profit − extra.
        self.profit_usdt = super::buy_bound::after_buy(self.profit_usdt, extra, paid)?;
        self.min_usdt = self.min_usdt.max(paid.checked_mul(min_pct)?.checked_div(Decimal::ONE_HUNDRED)?);
        Some(self)
    }

    /// Решение 770: выход обмена — в валюте, единица которой стоит `rate` валюты сети. Прочие суммы бюджета остаются в валюте сети: по ним считаются
    /// ступени матрицы чаевых и цена газа. Покупка — без изменений. Ошибок нет.
    pub fn sold_at(mut self, k: Decimal) -> Self {
        if let Some(Gross::Sell { rate, .. }) = &mut self.planned_gross {
            *rate = k;
        }
        self
    }

    pub fn deadline(received: chrono::DateTime<chrono::Utc>, limit: u64) -> Option<Instant> {
        let age = u64::try_from((chrono::Utc::now() - received).num_milliseconds()).ok()?;
        Instant::now().checked_add(std::time::Duration::from_millis(limit.checked_sub(age)?))
    }
}

tokio::task_local! { static BUDGET: Option<ProfitBudget>; }

pub fn current() -> Option<ProfitBudget> {
    BUDGET
        .try_with(|b| *b)
        .ok()
        .flatten()
        .filter(|b| Instant::now() < b.expires)
}

pub async fn scope<T>(value: Option<ProfitBudget>, future: impl Future<Output = T>) -> T {
    BUDGET.scope(value, future).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_more_expensive_buy_must_still_cover_the_percentage_on_the_actual_spend() {
        let budget = ProfitBudget {
            profit_usdt: Decimal::from(17), min_usdt: Decimal::from(10),
            planned_gross: Some(Gross::Buy { cost: Decimal::from(100), min_pct: Decimal::TEN }),
            native_usdt: None, rate_capacity_usdt: None, expires: Instant::now(),
        };
        let updated = budget.after_buy(Decimal::from(106)).unwrap();
        assert_eq!(updated.profit_usdt, Decimal::from(11));
        assert_eq!(updated.min_usdt, Decimal::new(106, 1));
        assert_eq!(budget.after_buy(Decimal::from(99)).unwrap().profit_usdt, budget.profit_usdt);
    }
}
