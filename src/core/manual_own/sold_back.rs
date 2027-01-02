//! Файл: core/manual_own/sold_back.rs
//! Что делает: решение 587 — куда уйдут деньги сделки после «Продано вручную»: для вопроса до нажатия (plan), для причины
//! «не вернулись» и вопроса «Перегнать» (numbers, retry), для ответа после закрытия (states). Числа — те же функции, что у
//! самого перегона: cash_return_parts.rs (площадки, сумма), cash_return_deal.rs (wanted, return_block).
//! Кто вызывает: sold_text.rs, human_sale.rs (numbers), manual_cash.rs (retry).
//! От чего зависит: cash_return_deal.rs, cash_return_parts.rs, human_sale.rs, circle_legacy.rs, notify/human.rs.
//! Настройки: usdt_return.mode, venue.quote_asset, venue.cex_cex, venue.cex_cex_deny (через cash_return_deal.rs).

use rust_decimal::Decimal;

use crate::core::cash_return_deal as ret;
use crate::core::cash_return_state::{Label, UsdtReturn};
use crate::core::deal::Deal;
use crate::core::engine::Core;
use crate::core::cash_return_state::doubt::maybe_sent;
use crate::core::manual_cash_credit::retry_words;
use crate::core::types::VenueId;
use crate::notify::human as hu;

/// Что будет с деньгами после закрытия.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Back {
    /// Бот везёт на `to` свою выручку `own` и ввод человека; без проверки ввода — не больше `share`.
    Goes { to: String, own: Decimal, share: Decimal },
    /// Ввод уже на площадке покупки; `text` — что бот везёт сам (или «перевода не будет»).
    Stays(String),
}

/// «N USDT своей выручки (за вычетом комиссии) и » — или пусто, если бот ничего не везёт. Ошибок нет.
pub(super) fn own_words(own: Decimal, unit: &str) -> String {
    if own <= Decimal::ZERO {
        return String::new();
    }
    format!("{} своей выручки (за вычетом комиссии) и ", hu::amount(own, unit))
}

/// Куда уйдут деньги после закрытия. Принимает: ядро, сделку, остаток человека, монету площадки. Ошибок нет.
pub(super) fn plan(core: &Core, d: &Deal, qty: Decimal, unit: &str) -> Back {
    let (to, here) = (&d.direction.buy_on, hu::venue(&d.at.0));
    if crate::core::circle_legacy::is_cycle(d) {
        return Back::Stays(format!("Возврата у сделки круга нет — деньги останутся на {here}"));
    }
    // Части бота — как их посчитает закрытие: площадка продаж, выручка минус комиссия, перевод разрешён.
    let venues = crate::core::cash_return_parts::sell_venues(d).into_iter();
    let own: Vec<(VenueId, Decimal)> = venues
        .filter(|v| v != to && ret::return_block(core, d, v, to).is_none())
        .map(|v| (v.clone(), ret::amount_of(core, d, &v)))
        .filter(|(_, a)| *a > Decimal::ZERO)
        .collect();
    let sum = own.iter().map(|p| p.1).sum();
    let on = ret::wanted(core, d);
    if d.at == *to {
        let from: Vec<String> = own.iter().map(|(v, a)| format!("{} с {}", hu::amount(*a, unit), hu::venue(&v.0))).collect();
        return Back::Stays(if on && !from.is_empty() {
            format!("Ваши деньги уже на {here}; бот вернёт {}", from.join(", "))
        } else {
            "Деньги уже на площадке покупки — перевода не будет".into()
        });
    }
    if !on {
        return Back::Stays(format!("Возврат по сделке выключен (usdt_return.mode не per_trade) — деньги останутся на {here}"));
    }
    if let Some(why) = ret::return_block(core, d, &d.at, to) {
        return Back::Stays(format!("Перевод с {here} бот не начнёт: {why} — деньги останутся на {here}"));
    }
    let share = super::human_sale::share(d, qty);
    Back::Goes { to: hu::venue(&to.0), own: sum, share }
}

/// Три числа неподтверждённого ввода и чьи деньги уйдут — причина «не вернулись» и вопрос «Перегнать». Принимает: сделку,
/// площадку части, сумму части, монету. Ошибок нет.
pub fn numbers(d: &Deal, v: &VenueId, part: Decimal, unit: &str) -> String {
    let got = super::human_sale::sum_at(d, v);
    let share: Decimal = d.human_sales.iter().filter(|h| h.venue == *v).map(|h| h.share).sum();
    format!(
        "ввод {}; вложено в остаток {}; вся сумма {}. Бот не видит, чьи это деньги: уйдут свободные деньги {}, не больше этой суммы",
        hu::amount(got, unit),
        hu::amount(share, unit),
        hu::amount(part, unit),
        hu::venue(&v.0)
    )
}

/// Приписка к вопросу «Перегнать» у части с вводом человека (ввода нет — пусто). Принимает: как numbers. Ошибок нет.
pub fn retry(d: &Deal, v: &VenueId, part: Decimal, unit: &str) -> String {
    if super::human_sale::sum_at(d, v) <= Decimal::ZERO {
        return String::new();
    }
    format!(" Из «Продано вручную»: {}.", numbers(d, v, part, unit))
}

/// Состояние частей возврата словами. Принимает: сделку из учёта, монету. Возвращает: пусто — частей нет. Ошибок нет.
pub(super) fn states(d: &Deal, unit: &str) -> String {
    let to = hu::venue(&d.direction.buy_on.0);
    let word = |p: &UsdtReturn| {
        let at = hu::venue(&p.venue().0);
        match p.label() {
            Label::Going { amount, .. } => format!("{} {at} → {to}: перевод начат", hu::amount(amount, unit)),
            Label::Waits { amount, .. } => format!("{} {at} → {to}: ждёт повтора", hu::amount(amount, unit)),
            Label::Swaps { left, give, take, at, step, .. } => {
                format!("{} на {}: обмен в {take}, {}", hu::amount(left, give), hu::venue(&at.0), step.words())
            }
            Label::Back { credited, .. } => format!("{} {at} → {to}: вернулись", hu::amount(credited, unit)),
            Label::ByHand { amount, .. } => format!("{} {at}: перегнано вручную", hu::amount(amount, unit)),
            Label::Lost { amount, why, .. } => {
                format!("{} на {at} — ждут кнопки «{}»: {why}", hu::amount(amount, unit), retry_words(maybe_sent(p)).0)
            }
        }
    };
    let all = crate::core::cash_return_parts::all(d);
    all.into_iter().map(word).collect::<Vec<_>>().join("; ")
}
