//! Immutable admission of the swap currently being submitted. Never inherited by
//! background maintenance, approvals or independent recoveries.
use rust_decimal::Decimal;
use std::future::Future;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub struct ProfitBudget {
    pub profit_usdt: Decimal,
    pub min_usdt: Decimal,
    pub planned_gross: Option<Decimal>,
    pub native_usdt: Option<Decimal>,
    /// Maximum spend covered by this price level. Cycle rates have their own admission.
    pub rate_capacity_usdt: Option<Decimal>,
    pub expires: Instant,
}

impl ProfitBudget {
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
