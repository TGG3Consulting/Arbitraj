//! Файл: core/credit_range.rs
//! Что делает: решение 525 — доказуемый диапазон прихода перевода для зачисления по блокчейну (решение 151) вместо
//! точки «ожидаемый приход ± допуск». Биржа удерживает комиссию вывода сама; справочник комиссии может быть больше
//! факта (14.12, 10SET Bitget: справочник 315.4068483, факт 118.5770751), поэтому приход лежит между:
//! - низ: `to_sell(wire_справочника · (1 − налог)) · (1 − допуск/100)`;
//! - верх: `to_sell(сумма запроса · (1 − налог))` — на провод не уходит больше суммы запроса.
//!
//! Биржа удержала больше справочника — приход ниже низа: он сопоставляется только по хешу (низ не расширяется).
//! Однозначность (pick_range): приход засчитывается без хеша, только если он в диапазоне ровно одного ожидания;
//! ожидание с неизвестным диапазоном (блокатор, credit_park.rs) «может всё» и всегда даёт неоднозначность.
//! Кто вызывает: credit_expect.rs (bounds), credit_event.rs и credit_chain.rs (covers, pick_range); тесты.
//! От чего зависит: settlement_unit.rs (UnitRatio), credit_match.rs (Pick), credit_watch.rs (Ticket).
//! Настройки: допуск — transfer.credit_amount_tolerance_pct (читают вызывающие).

use rust_decimal::Decimal;

use super::credit_match::Pick;
use super::credit_watch::{Ticket, lock};
use super::settlement_unit::UnitRatio;

/// Диапазон прихода ожидания.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    /// Приход доказуемо в [lo, hi].
    Known { lo: Decimal, hi: Decimal },
    /// Диапазон неизвестен (арифметика не сошлась, ожидание не посчитано): может принадлежать любой приход.
    Unknown,
}

impl Range {
    /// Попадает ли приход в диапазон. Unknown — всегда да. Ошибок нет.
    pub fn contains(&self, got: Decimal) -> bool {
        match self {
            Range::Known { lo, hi } => *lo <= got && got <= *hi,
            Range::Unknown => true,
        }
    }
}

/// Диапазон по сумме запроса и сумме «на проводе» по справочнику. Принимает: сумму запроса вывода (req), сумму на
/// проводе по справочнику (wire_ref), налог перевода в процентах, единицы (решение 418 rest), допуск в процентах.
/// Возвращает: Range::Known. Ошибки: текст — пересчёт единиц не удался, низ выше верха или верх не больше нуля.
pub fn bounds(
    req: Decimal,
    wire_ref: Decimal,
    tax_pct: Decimal,
    ratio: &UnitRatio,
    tol_pct: Decimal,
) -> Result<Range, String> {
    let keep = Decimal::ONE - tax_pct / Decimal::ONE_HUNDRED;
    let hi = ratio.to_sell(req * keep)?;
    let lo = ratio.to_sell(wire_ref * keep)? * (Decimal::ONE - tol_pct / Decimal::ONE_HUNDRED);
    if hi <= Decimal::ZERO || lo > hi {
        return Err(format!("диапазон прихода не сошёлся: низ {lo}, верх {hi}"));
    }
    Ok(Range::Known { lo, hi })
}

/// Диапазон вокруг известного количества (± допуск) — например, когда фактическая комиссия вывода уже известна.
/// Принимает: количество, допуск в процентах. Ошибок нет.
pub fn point(qty: Decimal, tol_pct: Decimal) -> Range {
    let d = qty.abs() * tol_pct / Decimal::ONE_HUNDRED;
    Range::Known {
        lo: qty - d,
        hi: qty + d,
    }
}

/// Выбор по диапазонам. Принимает: диапазоны кандидатов, приход. Возвращает: One — ровно один содержит приход и
/// среди кандидатов нет Unknown; Many — содержащих (включая Unknown) больше одного или есть Unknown рядом с одним;
/// None — ни одного. Ошибок нет.
pub fn pick_range(ranges: &[Range], got: Decimal) -> Pick {
    let hits: Vec<usize> = ranges
        .iter()
        .enumerate()
        .filter(|(_, r)| r.contains(got))
        .map(|(i, _)| i)
        .collect();
    match hits.as_slice() {
        [] => Pick::None,
        [one] if ranges[*one] != Range::Unknown => Pick::One(*one),
        [_] => Pick::Many(1),
        many => Pick::Many(many.len()),
    }
}

impl Ticket {
    /// Решение 525: диапазон прихода ожидания (credit_expect.rs при регистрации). Принимает: диапазон. Ошибок нет.
    pub fn set_range(&self, r: Range) {
        if let Some(e) = lock(&self.core).list.get_mut(&self.id) {
            e.range = Some(r);
        }
    }
}
