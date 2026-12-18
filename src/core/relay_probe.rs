//! Файл: core/relay_probe.rs
//! Что делает: решение 526 (BILL 14.12: «Продать и перегнать» выбрала «здесь 50.89» по модели, против mexc 50.15, а
//! продажа здесь откатывалась minOut снова — круг) — оценка «здесь» по факту пробы продажи (gateway/sell_probe.rs,
//! метка в тексте отказа алерта deal.alert_was.error):
//! - факта нет — оценка «здесь» как раньше (модель);
//! - откат по minOut и реальный выход R есть — «здесь» = min(модель, R) в той же базе стоимости: недостача пробы
//!   (X − R) / X (доля, без единиц) снимается с выручки здесь как доля валового выхода qty × средняя цена той же
//!   котировки (затраты вне цены — те же, формула стоимости deal_quote не меняется); единица пробы не валюта сети
//!   сделки (или валюта не задана) — R не сравнивается, «здесь» по модели с пометкой (ревью 526, Н1);
//! - проба откатилась без R или не по minOut — «здесь» исключено (продажа здесь не исполнима).
//!
//! К1 критики: «здесь» исключено и целей нет — не продажа здесь, а остановка с причиной (manual_relay.rs).
//! Кто вызывает: core/manual_relay.rs.
//! От чего зависит: gateway/sell_probe.rs; валюту сети сделки передаёт вызывающий (core/net_cash.rs of_dir). Перенос в
//! линию 1218: константы LEDGER_QUOTE нет (решение 530) — сравнение с валютой сети сделки; живой BSC — USDT, как было.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::gateway::sell_probe::SellProbe;

/// Оценка «здесь» с учётом пробы.
#[derive(Debug, Clone, PartialEq)]
pub enum Here {
    /// Как раньше: факта пробы нет.
    Model,
    /// Как раньше (по модели), с пометкой: R пробы не в валюте сети сделки (ревью 526, Н1).
    ModelNote(String),
    /// По пробе: min(модель, R) в базе выручки; строка — для хронологии.
    Capped(Decimal, String),
    /// Исключено из выбора: причина.
    Excluded(String),
}

/// Оценка «здесь» по факту пробы (чистая функция). Принимает: факт (None — нет), выручку здесь по модели (net, в валюте
/// сети), валовой выход той же котировки (qty × средняя цена), валюту сети сделки (None — не задана). Возвращает: Here.
/// Ошибок нет.
pub fn here(p: Option<&SellProbe>, net: Option<Decimal>, gross: Option<Decimal>, cash: Option<&str>) -> Here {
    let Some(p) = p else { return Here::Model };
    let when = format!("проба блока {}, время {}", p.block, p.ts);
    let r6 = |d: Decimal| d.round_dp(6).normalize();
    let real = match (p.min_out, p.real_out) {
        (true, Some(r)) => r,
        (true, None) => {
            return Here::Excluded(format!("продажа здесь откатилась по minOut, реальный выход не получен ({when})"));
        }
        (false, _) => {
            return Here::Excluded(format!("проба продажи здесь откатилась не по minOut ({when})"));
        }
    };
    // Ревью 526, Н1: единица пробы не валюта сети — R не сравнивается, «здесь» по модели (как до 526), не исключено.
    if cash.is_none_or(|c| p.unit != c) || p.model <= Decimal::ZERO {
        let cash = cash.unwrap_or("валюте сети (не задана)");
        return Here::ModelNote(format!(
            "реальный выход пробы {} {} не сравнивается с оценкой в {cash} ({when}) — здесь по модели",
            r6(real),
            p.unit
        ));
    }
    let (Some(net), Some(gross)) = (net, gross) else {
        return Here::Excluded(format!("нет котировки здесь; реальный выход пробы {} {} ({when})", r6(real), p.unit));
    };
    let short = ((p.model - real) / p.model).max(Decimal::ZERO);
    let v = net - short * gross;
    Here::Capped(
        v,
        format!(
            "реально {} {u} при модели {} {u} ({when}) → здесь {}",
            r6(real),
            r6(p.model),
            r6(v),
            u = p.unit
        ),
    )
}
