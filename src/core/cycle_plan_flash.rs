//! Файл: core/cycle_plan_flash.rs
//! Что делает: решение 567 (И12, С4, Т2) — части плана цикла РЕЖИМА ЗАЙМА (c.flash задан) для core/cycle_plan.rs:
//! - бюджет (limits): потолок ЗАЙМА — dex_dex.loan_max_usd площадки (решение 667: круги за свои деньги его не читают); не
//!   задана — money.max_per_trade_usd пары «DEX · DEX ↔ DEX» (решение 242), как было;
//!   money.max_per_coin_usd − экспозиция не применяется (своих денег в базе нет); сухой режим — ещё dry.budget_usdt;
//! - потолок входа (cap): бюджет ∧ доступно у кредитора (CycleQuote.loan_cap × курс базы) вместо баланса кошелька;
//! - шаг подбора: dex_dex.size_step_usd / курс базы (одна цифра на любую базу, USD-монета сети);
//! - прибыль: (чистая − комиссия займа) × курс базы;
//! - граница выхода min_out (смысл прежний — наименьший допустимый выход в базе): вход + комиссия займа + затраты +
//!   порог / курс, не ниже ожидаемого × (1 − допуск). Адаптер (этап 6) выводит minOut исполнителя = вход + комиссия и
//!   minProfit заёмщика = min_out − вход − комиссия.
//!
//! Кто вызывает: core/cycle_plan.rs (plan_as); profit — ещё core/cycle_curve.rs (решение 599: цель подбора = порог).
//! От чего зависит: core/{cycle_plan, venue_dir, net_limits, dry}.rs, settings, core/types (CycleQuote).
//! Настройки: dex_dex.loan_max_usd [площадка DEX], money.max_per_trade_usd [пара DEX · DEX↔DEX], dex_dex.size_step_usd [площадка DEX], dry.budget_usdt.

use rust_decimal::Decimal;

use crate::core::types::{CycleQuote, DexCycle, VenueId};
use crate::gateway::errors::ErrorCode;
use crate::settings::read::At;

use super::engine::Core;

/// Что делает: бюджет займа по лимитам (см. шапку). Принимает: ядро, цикл, площадку. Ошибки: не задан лимит, ≤ 0.
pub fn limits(core: &Core, c: &DexCycle, v: &VenueId) -> Result<Decimal, String> {
    let s = &core.inner.deps.settings;
    let dir = super::cycle_plan::direction(core, c)?;
    let vd = super::venue_dir::of(core, &dir);
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let net = || super::net_limits::of_dex(core, v);
    let mut cap = match s.decimal("dex_dex.loan_max_usd", at) {
        Err(e) if e.code == ErrorCode::NotConfigured => s.decimal_net("money.max_per_trade_usd", vd, at, net),
        own => own,
    }
    .map_err(|e| e.message)?;
    if let super::dry::Mode::Dry(b) = super::dry::mode(s) {
        cap = cap.min(b?);
    }
    if cap <= Decimal::ZERO {
        return Err(format!("нет бюджета займа: потолок {cap} (dex_dex.loan_max_usd или money.max_per_trade_usd)"));
    }
    Ok(cap)
}

/// Что делает: потолок входа в USD-монете сети — бюджет ∧ доступно у кредитора. Принимает: бюджет, котировку с
/// кошельком (loan_cap). Ошибки: кредитор не дал потолка или он 0.
pub fn cap(budget: Decimal, probe: &CycleQuote, ticker: &str) -> Result<Decimal, String> {
    let loan = probe.loan_cap.unwrap_or_default();
    if loan <= Decimal::ZERO {
        return Err(format!("кредитор не даёт {ticker} — займа нет"));
    }
    Ok(budget.min(loan * probe.base_usdt))
}

/// Что делает: шаг подбора входа в базе = dex_dex.size_step_usd / курс базы. Ошибки: не задана, курса нет.
pub fn step(core: &Core, v: &VenueId, probe: &CycleQuote) -> Result<Decimal, String> {
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let usd = core
        .inner
        .deps
        .settings
        .decimal("dex_dex.size_step_usd", at)
        .map_err(|e| e.message)?;
    if probe.base_usdt <= Decimal::ZERO {
        return Err("нет курса базы в USD-монете сети — шаг входа не считается".into());
    }
    Ok(usd / probe.base_usdt)
}

/// Чистая прибыль в базе после комиссии займа (режим кошелька — комиссия 0) — и в расчёте, и в текстах. Ошибок нет.
pub fn net(q: &CycleQuote) -> Decimal {
    q.net_base - q.loan_fee_base
}

/// Прибыль плана и точки подбора в USD-монете сети: (чистая − комиссия займа) × курс базы. Ошибок нет.
pub fn profit(q: &CycleQuote) -> Decimal {
    net(q) * q.base_usdt
}

/// Граница выхода по порогу: вход + комиссия займа + затраты + порог / курс. Ошибок нет.
pub fn by_profit(q: &CycleQuote, min_usd: Decimal) -> Decimal {
    q.input + q.loan_fee_base + q.cost_base + min_usd / q.base_usdt
}
