//! Файл: report/rows_text.rs
//! Что делает: решение 257 — подписи и части строки листа «Сделки» отчёта «Итоги сделок» из учёта сделки:
//! - статус человеческими словами (шаг сделки — core/deal_text.rs step_name; у остановленной и «Беру на себя» — «итог —
//!   оценка»);
//! - направление итога (решение 258, Тигран 12.11: «Каждое направление имеет свой лимит. Все.»): пара «площадка × тип
//!   направления» — «BingX → DEX», «DEX → BingX», «BingX → биржа» (биржа ↔ биржа — у биржи ПОКУПКИ), «DEX ↔ DEX» — та же
//!   функция, что у бота в итоге дня и дневных лимитах (core/day_pair.rs of_kinds);
//! - состояние возврата USDT по частям (core/cash_return_state.rs) и его затраты (core/deal_return_cost.rs known);
//! - части плана из строк расчёта (core/costs.rs → Calc.costs в Deal.plan): запас на движение цены (PriceMoveReserve) и
//!   затраты возврата USDT (строки этапа «возврат USDT»), только вычитаемые (не в цене, не в количестве), как costs_usdt;
//! - подписи видов затрат (CostKind) для колонок разбивки.
//!
//! Кто вызывает: report/rows.rs.
//! От чего зависит: core/deal.rs, core/deal_text.rs, core/day_pair.rs, core/cash_return_state.rs, core/cash_return_parts.rs,
//! core/deal_return_cost.rs, core/types (CostKind), notify/human.rs (venue, money).
//! Настройки: нет.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::cash_return_state::{Label, UsdtReturn};
use crate::core::deal::{Deal, Step};
use crate::core::types::CostKind;
use crate::notify::human::{money, venue};

/// Статус сделки для человека. Ошибок нет.
pub fn status(d: &Deal) -> String {
    let s = crate::core::deal_text::step_name(d.step);
    match d.step {
        Step::Halted | Step::TakenOver => format!("{s} — итог: оценка позиции, не факт"),
        _ => s.to_string(),
    }
}

/// Направление итога сделки (пара «площадка × тип направления») — правилом бота (core/day_pair.rs; см. шапку).
/// Принимает: сделку, id площадок DEX. Возвращает: подпись пары для человека («DEX → MEXC»). Ошибок нет.
pub fn owner_pair(d: &Deal, dex: &BTreeSet<String>) -> String {
    let p = crate::core::day_pair::of_kinds(&d.direction, |v| dex.contains(v));
    crate::core::day_pair::label(&p)
}

/// Состояние одной части возврата USDT. Ошибок нет.
fn part(p: &UsdtReturn) -> String {
    match p.label() {
        Label::Going { amount, from, to } => format!(
            "идёт: {} USDT {} → {}",
            money(amount),
            venue(&from.0),
            venue(&to.0)
        ),
        Label::Waits { amount, tries, .. } => {
            format!("ждёт повтора ({tries}): {} USDT", money(amount))
        }
        Label::Swaps { left, give, got, take, at, step, .. } => format!(
            "обмен валют на {}: осталось {} {give}, получено {} {take} — {}",
            venue(&at.0),
            money(left),
            money(got),
            step.words()
        ),
        Label::Back { amount, credited, .. } => format!(
            "вернулись: {} USDT, зачислено {}",
            money(amount),
            money(credited)
        ),
        Label::Lost { amount, at, .. } => format!(
            "не вернулись: {} USDT лежат на {}",
            money(amount),
            venue(&at.0)
        ),
        Label::ByHand { amount, credited, .. } => match credited {
            Some(c) => format!(
                "перегнано вручную: {} USDT, зачислено {}",
                money(amount),
                money(c)
            ),
            None => format!(
                "перегнано вручную: {} USDT, зачислено — неизвестно (затраты не в итоге)",
                money(amount)
            ),
        },
    }
}

/// Состояние возврата USDT сделки: части через «; »; возврата нет — причина или «не нужен». Ошибок нет.
pub fn usdt_return(d: &Deal) -> String {
    let parts = crate::core::cash_return_parts::all(d);
    if parts.is_empty() {
        return match &d.usdt_return_skip {
            Some(why) => format!("нет: {why}"),
            None => "нет возврата".into(),
        };
    }
    parts.into_iter().map(part).collect::<Vec<_>>().join("; ")
}

/// Части плана: (запас на движение цены, затраты возврата USDT) — сумма USDT вычитаемых строк Calc.costs.
/// Принимает: план сделки (JSON). Возвращает: None — у плана нет строк расчёта (цикл DEX ↔ DEX, старая запись).
pub fn plan_parts(plan: &Value) -> Option<(Decimal, Decimal)> {
    let costs = plan.get("costs")?.as_array()?;
    let (mut reserve, mut ret) = (Decimal::ZERO, Decimal::ZERO);
    for c in costs {
        let flag = |k: &str| c.get(k).and_then(Value::as_bool).unwrap_or(false);
        if flag("in_price") || flag("in_qty") {
            continue;
        }
        let usdt = c
            .get("usdt")
            .and_then(|u| serde_json::from_value::<Decimal>(u.clone()).ok())
            .unwrap_or_default();
        let kind = c
            .get("kind")
            .and_then(|k| serde_json::from_value::<CostKind>(k.clone()).ok());
        if kind == Some(CostKind::PriceMoveReserve) {
            reserve += usdt;
        } else if c.get("stage").and_then(Value::as_str)
            == Some(crate::core::costs_types::RETURN_STAGE)
        {
            ret += usdt;
        }
    }
    Some((reserve, ret))
}

/// Подпись вида затраты для колонки разбивки. Ошибок нет.
pub fn cost_label(k: CostKind) -> &'static str {
    match k {
        CostKind::ProtocolFee => "Фиксированная плата протоколу, USDT",
        CostKind::TradeFee => "Торговые комиссии, USDT",
        CostKind::PoolFee => "Комиссия пула, USDT",
        CostKind::StepRemainder => "Остаток шага, USDT",
        CostKind::Gas => "Газ обменов, USDT",
        CostKind::ApproveGas => "Газ approve, USDT",
        CostKind::TransferGas => "Газ перевода монеты, USDT",
        CostKind::WrapGas => "Газ обёртки BNB, USDT",
        CostKind::BuyTax => "Налог токена (покупка), USDT",
        CostKind::SellTax => "Налог токена (продажа), USDT",
        CostKind::TransferTax => "Налог токена (перевод), USDT",
        CostKind::TransferShortfall => "Недостача перевода, USDT",
        CostKind::DepositHold => "Удержание биржи при зачислении, USDT",
        CostKind::HookImpact => "Влияние крючка пула, USDT",
        CostKind::ChannelTip => "Чаевые канала и газ их перевода, USDT",
        CostKind::WithdrawFee => "Комиссия вывода, USDT",
        CostKind::UsdtReturn => "Возврат USDT (затраты), USDT",
        CostKind::SwapCex => "Обмен валюты на бирже, USDT",
        CostKind::SwapDex => "Обмен валюты на кошельке, USDT",
        CostKind::PriceMoveReserve => "Запас на движение цены, USDT",
    }
}
