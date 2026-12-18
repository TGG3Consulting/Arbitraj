//! Файл: core/cycle_pick_base.rs
//! Что делает: суд С-8-2 (Н-3 review-8) — при X > 1 кошельках «DEX ↔ DEX» сигнал режима кошелька берёт ПЕРВЫЙ
//! СВОБОДНЫЙ кошелёк, у которого есть база сигнала: кошелёк, выбранный cycle_wallets.rs pick_for, проверяется планом
//! (cycle_plan.rs plan_as — тот же запрос котировки с кошельком, свободная база кошелька); план отказал «у кошелька нет
//! базы» (no_base) — следующий свободный подходящий по режиму кошелёк списка (pick_except), прошедший risk::can_open_as;
//! таких нет — причина «нет свободного кошелька с базой». Иной отказ плана — как раньше (следующий кандидат). Один
//! кошелёк (X = 1) и режим займа — побайтно как раньше (план один раз).
//! Кто вызывает: core/cycle_watch.rs (plan), core/cycle_plan.rs (no_base — текст отказа).
//! От чего зависит: core/{cycle_plan, cycle_wallets, risk}.rs.
//! Настройки: нет.

use std::future::Future;

use crate::core::types::{DexAccountId, DexCycle, Direction, VenueId};

use super::cycle_plan::{self, CyclePlan};
use super::engine::Core;

/// Хвост отказа плана «у кошелька нет базы» — по нему ищется следующий кошелёк.
pub const NO_BASE_TAIL: &str = " — вход цикла 0";

/// Что делает: текст отказа «у кошелька нет базы». Ошибок нет.
pub fn no_base(ticker: &str) -> String {
    format!("у кошелька нет {ticker}{NO_BASE_TAIL}")
}

/// Что делает: причина «нет свободного кошелька с базой». Ошибок нет.
pub fn none_with(ticker: &str) -> String {
    format!("нет свободного кошелька DEX ↔ DEX с базой {ticker}")
}

/// Что делает: перебор кошельков (см. шапку), общий для сделки и теста. Принимает: первый кошелёк (pick_for), следующий
/// свободный кроме уже испробованных, допуск кошелька (can_open_as), план на кошельке. Возвращает: итог плана.
/// Ошибки (текст): отказ плана; none_with — ни у одного свободного кошелька базы нет.
pub async fn first_with_base<T, F, Fut>(
    first: DexAccountId,
    ticker: &str,
    next: impl Fn(&[String]) -> Option<DexAccountId>,
    admit: impl Fn(&DexAccountId) -> bool,
    plan: F,
) -> Result<T, String>
where
    F: Fn(DexAccountId) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let mut tried: Vec<String> = Vec::new();
    let mut w = first;
    loop {
        tried.push(w.0.clone());
        if admit(&w) {
            match plan(w.clone()).await {
                Err(why) if why.ends_with(NO_BASE_TAIL) => {}
                r => return r,
            }
        }
        match next(&tried) {
            Some(n) => w = n,
            None => return Err(none_with(ticker)),
        }
    }
}

/// Что делает: план цикла с выбором кошелька с базой (см. шапку). Принимает: ядро, площадку, цикл, направление, кошелёк
/// pick_for (None — один кошелёк), список. Возвращает: план. Ошибки (текст): как plan_as; none_with.
pub async fn plan(
    core: &Core,
    v: &VenueId,
    c: &DexCycle,
    d: &Direction,
    w: Option<DexAccountId>,
    list: &[String],
) -> Result<CyclePlan, String> {
    let Some(first) = w.clone().filter(|_| c.flash.is_none()) else {
        return cycle_plan::plan_as(core, c, None, w).await;
    };
    let next = |tried: &[String]| super::cycle_wallets::pick_except(core, v, c, list, tried);
    let admit = |x: &DexAccountId| x.0 == first.0 || super::risk::can_open_as(core, d, Some(x.clone())).is_ok();
    first_with_base(first.clone(), &c.base_ticker, next, admit, |x| cycle_plan::plan_as(core, c, None, Some(x))).await
}
