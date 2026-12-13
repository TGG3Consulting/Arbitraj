//! Файл: core/credit_visible_text.rs
//! Что делает: решение 522 — текст «депозит не стал виден за предел» с цифрами того же расчёта доли (credit_apply::input,
//! credit_split::split): запись, факт, пул ждущих (факт − подтверждённые − посторонние), записи ждущих и сколько их,
//! ожидаемое удержание и допуск, порог (записи × (1 − удержание) × (1 − допуск)), перечитываний (событий, опросов).
//! По этой строке видно, почему ждали весь предел (удержание биржи больше ожидаемого, вторая ждущая без депозита).
//!
//! Кто вызывает: core/credit_visible.rs (wait).
//! От чего зависит: credit_apply.rs, credit_split.rs, credit_fact.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::deal::Deal;
use super::engine::Core;
use super::remain_others::Others;

/// Что делает: строка выхода по пределу. Принимает: ядро, сделку, последний факт, других, предел мс, (событий, опросов).
/// Возвращает: текст. Ошибок нет.
pub fn timeout(
    core: &Core,
    deal: &Deal,
    fact: Decimal,
    o: &Others,
    limit: u64,
    n: (u32, u32),
) -> String {
    let i = super::credit_apply::input(core, deal, fact, o);
    let sp = super::credit_split::split(&i);
    let hundred = Decimal::ONE_HUNDRED;
    let keep = (Decimal::ONE - i.hold_pct / hundred).max(Decimal::ZERO);
    let tol = Decimal::ONE - i.tol_pct / hundred;
    let record = super::credit_fact::here(deal).map_or(deal.qty, |c| c.record);
    format!(
        "{}: депозит не стал виден в балансе {} за {limit} мс (решение 522): запись {record}, на счёте {fact}, пул ждущих \
         {} (факт − подтверждённые {} − посторонние {}), записей ждущих {} ({} сделок), ожидаемое удержание {} %, \
         допуск {} %, порог {}; перечитываний {} (событий {}, опросов {}) — дальше как без настройки (решение 413)",
        deal.id,
        deal.at.0,
        sp.pool,
        i.confirmed,
        sp.outsider,
        sp.records,
        i.pending.len(),
        i.hold_pct,
        i.tol_pct,
        sp.records * keep * tol,
        n.0 + n.1,
        n.0,
        n.1
    )
}
