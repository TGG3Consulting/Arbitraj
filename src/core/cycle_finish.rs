//! Файл: core/cycle_finish.rs
//! Что делает: план цикла DEX ↔ DEX из найденного входа (решение 124): ранний выход 337, порог dex_dex.min_profit_usd,
//! граница minOut и пояснение. Вынесено из cycle_plan.rs (решение 603) — чтобы сторож сверял план с прежним
//! (tests/core_size_same_601.rs). Тексты показывают чистую прибыль ПОСЛЕ комиссии займа (cycle_plan_flash.rs net).
//! Кто вызывает: core/cycle_plan.rs (plan_as), тесты.
//! От чего зависит: core/{cycle_plan, cycle_plan_flash, size, size_early}.rs, settings.
//! Настройки: size.early_exit_margin_usd, size.early_check_steps — только в тексте раннего выхода.

use rust_decimal::Decimal;

use crate::core::types::{CycleQuote, DexAccountId, DexCycle};
use crate::settings::store::Store;

use super::cycle_plan::CyclePlan;
use super::size::Found;

/// Условия плана: цикл, касса, кошелёк, потолок входа (валюта сети), свободная база, курс учёта, (порог прибыли,
/// допуск проскальзывания в %), валюта сети для текстов.
pub struct End<'a> {
    pub cycle: &'a DexCycle,
    pub physical_cash: Option<crate::settings::cycle_cash::Profile>,
    pub account: DexAccountId,
    pub cap: Decimal,
    pub wallet: Decimal,
    pub ledger_rate: Decimal,
    pub limits: (Decimal, Decimal),
    pub cash: &'a str,
}

/// Что делает: план (см. шапку). Принимает: настройки, итог подбора, условия. Ошибки: текст — ниже порога.
pub fn finish(s: &Store, found: Found<CycleQuote>, e: End) -> Result<CyclePlan, String> {
    let (cap, cash, (min_usd, slip), base) = (e.cap, e.cash, e.limits, &e.cycle.base_ticker);
    if found.early {
        let (best, what) = (found.best.profit, "подбор входа цикла");
        return Err(super::size_early::reason(s, best, min_usd, what, cash));
    }
    let q = found.best.data;
    // Порог — прибыль той же функцией, что у подбора (решение 599); подпись — валютой сети (cycle_ledger.rs).
    let (net, profit_usd) = (
        super::cycle_plan_flash::net(&q),
        super::cycle_plan_flash::profit(&q),
    );
    if profit_usd < min_usd {
        return Err(format!(
            "лучший вход {} {base}: чистая прибыль {net} (≈ {} {cash}) ниже порога dex_dex.min_profit_usd {min_usd}",
            q.input,
            profit_usd.round_dp(6)
        ));
    }
    // Режим кошелька — комиссия займа 0.
    let by_profit = super::cycle_plan_flash::by_profit(&q, min_usd);
    let by_slip = q.output * (Decimal::ONE - slip / Decimal::ONE_HUNDRED);
    let mut size = found.choice;
    size.why = format!(
        "наибольшая чистая прибыль цикла {net} {base} на входе {} (бюджет {cap} {cash})",
        q.input
    );
    Ok(CyclePlan {
        physical_cash: e.physical_cash,
        account: e.account,
        cycle: e.cycle.clone(),
        input: q.input,
        min_out: by_profit.max(by_slip),
        ledger_rate: e.ledger_rate,
        profit_usd,
        budget_usd: cap,
        wallet_base: e.wallet,
        quote: q,
        size,
    })
}
