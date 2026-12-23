//! Файл: tests/size_base/plan.rs
//! Что делает: ЭТАЛОН (см. mod.rs) — дословный хвост плана цикла (core/cycle_plan.rs plan_as после подбора) и текст
//! раннего выхода (core/size_early.rs reason) ветки 7c508a512; заменены только пути super:: → arb::core:: и обёртка: условия
//! — параметрами, ошибка — текстом. Не править.
//! Кто вызывает: tests/core_plan_same_603.rs.
//! От чего зависит: arb::core::{cycle_plan, cycle_plan_flash, size_early}.

use arb::core::cycle_plan::CyclePlan;
use arb::core::size_early::MARGIN;
use arb::core::types::{CycleQuote, DexAccountId, DexCycle};
use arb::settings::store::Store;
use rust_decimal::Decimal;

use super::Base;

/// План из итога подбора: настройки, цикл, режим займа, (потолок, свободная база), (порог, допуск %), валюта сети.
pub fn finish(
    s: &Store,
    found: Base<CycleQuote>,
    c: &DexCycle,
    flash: bool,
    (cap, wallet): (Decimal, Decimal),
    (min_usd, slip): (Decimal, Decimal),
    cash: &str,
) -> Result<CyclePlan, String> {
    let (physical_cash, ledger_rate) = (None, Decimal::ONE);
    let account = DexAccountId("w1".into());
    if found.early {
        let m = arb::core::size_early::margin(s);
        return Err(reason(
            found.best.profit,
            min_usd,
            m,
            "подбор входа цикла",
            cash,
        ));
    }
    let q = found.best.data;
    // Порог в USDT (решение 124): одна настройка для базовых USDT и WBNB; в базовую — по курсу пулов адаптера.
    let profit_usd = if flash { arb::core::cycle_plan_flash::profit(&q) } else { q.net_base * q.base_usdt };
    // Решение арбитра 29.11.2026: курс base_usdt уже в единице учёта сети (cycle_ledger.rs) — подпись валютой сети.
    if profit_usd < min_usd {
        return Err(format!(
            "лучший вход {} {}: чистая прибыль {} (≈ {} {cash}) ниже порога dex_dex.min_profit_usd {min_usd}",
            q.input,
            c.base_ticker,
            q.net_base,
            profit_usd.round_dp(6)
        ));
    }
    let by_profit = if flash {
        arb::core::cycle_plan_flash::by_profit(&q, min_usd)
    } else {
        q.input + q.cost_base + min_usd / q.base_usdt
    };
    let by_slip = q.output * (Decimal::ONE - slip / Decimal::ONE_HUNDRED);
    let mut size = found.choice;
    size.why = format!(
        "наибольшая чистая прибыль цикла {} {} на входе {} (бюджет {cap} {cash})",
        q.net_base, c.base_ticker, q.input
    );
    Ok(CyclePlan {
        physical_cash,
        account,
        cycle: c.clone(),
        input: q.input,
        min_out: by_profit.max(by_slip),
        ledger_rate,
        profit_usd,
        budget_usd: cap,
        wallet_base: wallet,
        quote: q,
        size,
    })
}

/// Что делает: текст отказа по раннему выходу. Принимает: лучшую прибыль, порог, запас, пояснение выбора, валюту сети
/// (решение 530: прибыль и порог — в валюте сети направления). Возвращает: текст. Ошибок нет.
pub fn reason(
    best: Decimal,
    min_usd: Decimal,
    margin: Option<Decimal>,
    why: &str,
    unit: &str,
) -> String {
    format!(
        "ранний выход подбора: лучшая прибыль по границам и сетке {} {unit} ниже порога {min_usd} с запасом {MARGIN} {} — \
         уточнение и финальная котировка не считались ({why})",
        best.round_dp(4),
        margin.unwrap_or_default()
    )
}
