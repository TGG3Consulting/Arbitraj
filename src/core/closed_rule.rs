//! Файл: core/closed_rule.rs
//! Что делает: решение 670 — по какому правилу решена продажа монеты в Ethereum. Не вошла несколько раз подряд — closed_wait.rs повторяет её
//! по тому же правилу, а не начинает режим застрявшей монеты заново: продажа по истечении stuck.wait_ms ждала бы весь срок ещё раз.
//! Правило — из шага сделки и порога пере-замера (remeasure.rs Guard), с которыми продажа решена, и предела части (relay_part.rs); текст
//! причины не читается.
//! Память процесса, на сделку — последняя продажа. Другие сети — ничего не пишется.
//! Кто вызывает: core/remeasure.rs of_at (decided — через неё идёт каждая продажа sell.rs и sell_here_ok.rs), core/closed_wait.rs (take).
//! От чего зависит: deal.rs, remeasure.rs, relay_part.rs (capped), settings/closed_channels.rs. Настроек нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::settings::closed_channels;

use super::deal::{Deal, Step};
use super::relay_part;
use super::remeasure::Guard;

/// Правило продажи.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// «Продать, если выгодно, иначе — режим»: первая продажа, «Вернуть боту» (Open), цель перегона (MaxLoss 0).
    Entry(Guard),
    /// По рынку без порога: истёк срок «Ожидания», частичная покупка.
    Market(Guard),
    /// Кнопка человека: всё количество.
    Button,
    /// «Продать и перегнать» продавала часть: дальше — новая оценка площадок и новая часть.
    Relay,
    /// Режим застрявшей монеты по своему порогу.
    Mode(Guard),
}

/// Продажа удалась — правило не забирают: такая запись живёт не дольше.
const KEEP: Duration = Duration::from_secs(86_400);

static LAST: LazyLock<Mutex<HashMap<String, (Instant, Rule)>>> = LazyLock::new(Default::default);

fn last() -> MutexGuard<'static, HashMap<String, (Instant, Rule)>> {
    LAST.lock().unwrap_or_else(|p| p.into_inner())
}

/// Правило по шагу сделки, порогу и тому, действует ли предел части. Режим ставит шаг «Застряла» до своей продажи
/// (stuck.rs handle_as_is), обычная продажа идёт на шаге «Продажа», частичная покупка — на «Покупке». Ошибок нет.
pub fn of(step: Step, g: Guard, part: bool) -> Rule {
    match (step, g) {
        (_, Guard::Any) if part => Rule::Relay,
        (_, Guard::Any) => Rule::Button,
        (Step::Selling, Guard::Open(_)) => Rule::Entry(g),
        (Step::Selling, Guard::MaxLoss(max)) if max.is_zero() => Rule::Entry(g),
        (_, Guard::Open(_) | Guard::Off) => Rule::Market(g),
        (_, Guard::MaxLoss(_)) => Rule::Mode(g),
    }
}

/// Продажа сделки решена с порогом `g`. Ошибок нет.
pub fn decided(deal: &Deal, g: Guard) {
    if closed_channels::only(&deal.at.0) {
        let mut m = last();
        m.retain(|_, (at, _)| at.elapsed() < KEEP);
        m.insert(deal.id.clone(), (Instant::now(), of(deal.step, g, relay_part::capped(deal))));
    }
}

/// Правило последней продажи сделки. Записи нет — режим застрявшей монеты с начала. Ошибок нет.
pub fn take(deal: &str) -> Rule {
    last().remove(deal).map_or(Rule::Mode(Guard::Off), |(_, r)| r)
}

#[cfg(test)]
mod tests {
    use rust_decimal::Decimal;

    use super::super::remeasure::{PROFITABLE, PROFITABLE_OPEN};
    use super::*;

    #[test]
    fn the_rule_comes_from_the_step_and_the_guard() {
        let max = Guard::MaxLoss(Decimal::TEN);
        for (step, g, want) in [
            (Step::Selling, PROFITABLE_OPEN, Rule::Entry(PROFITABLE_OPEN)),
            (Step::Selling, PROFITABLE, Rule::Entry(PROFITABLE)),
            (Step::Stuck, PROFITABLE_OPEN, Rule::Market(PROFITABLE_OPEN)),
            (Step::Buying, PROFITABLE_OPEN, Rule::Market(PROFITABLE_OPEN)),
            (Step::Stuck, Guard::Off, Rule::Market(Guard::Off)),
            (Step::Stuck, PROFITABLE, Rule::Mode(PROFITABLE)),
            (Step::Selling, max, Rule::Mode(max)),
            (Step::Stuck, max, Rule::Mode(max)),
            (Step::Stuck, Guard::Any, Rule::Button),
        ] {
            assert_eq!(of(step, g, false), want, "{step:?} {g:?}");
        }
        assert_eq!(of(Step::Selling, Guard::Any, true), Rule::Relay);
    }
}
