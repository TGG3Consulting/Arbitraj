//! Файл: core/credit_recover_kind.rs
//! Что делает: решение 660 (вынесено из credit_recover_try.rs — размер файла) — какую сделку можно дорешить: вид по копии в
//! алерте и записи в памяти (описание видов — credit_recover_try.rs) и сделка для пробы. Чистое, без замков ядра.
//! Кто вызывает: credit_recover_try.rs, credit_recover.rs, credit_visible_watch.rs, tests/credit_queue_660_gtai.rs.
//! От чего зависит: credit_fact.rs, deal.rs, restart_resolve.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::StuckAlert;

use super::credit_fact as cf;
use super::deal::{Deal, Step};

/// Вид сделки, которую можно дорешить (шапка); порядок — очередь попыток круга.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Zero,
    Halted,
    Short,
    Rest,
    Stale,
}

/// Что делает: вид сделки, ждущей человека, по копии в алерте (шапка). Чистое. Принимает: копию, алерт, запись памяти,
/// порог короткой доли (credit_queue::enough). Возвращает: None — не наша: идёт восстановление баланса, исход продажи
/// неизвестен, запись депозита другая или количество копии окончательно. Ошибок нет.
pub fn ours(copy: &Deal, alert: &StuckAlert, mem: &Deal, enough: Decimal) -> Option<Kind> {
    if alert.balance_recovery.is_some() || mem.sale_unsure || mem.step != Step::WaitingHuman {
        return None;
    }
    let (c, m) = (cf::here(copy)?, cf::here(mem)?);
    if (&c.venue, c.record) != (&m.venue, m.record) {
        return None;
    }
    let rest = cf::rest(copy).is_some();
    let short = copy.sells.is_empty() && c.share.is_some_and(|s| s < enough && copy.qty <= s);
    if m.share.is_none() {
        return c.share.is_none().then_some(Kind::Zero);
    }
    if cf::rest(mem).is_some() {
        return rest.then_some(Kind::Rest);
    }
    // Копия «доля 0» держит количество = запись депозита: монетами сделки оно не было.
    let had = c.share.map_or(Decimal::ZERO, |_| copy.qty);
    if (rest || short || c.share.is_none()) && mem.qty > had {
        return Some(Kind::Stale);
    }
    (short && !rest).then_some(Kind::Short)
}

/// Что делает: сделка для пробы и возврата: Zero, Short — снова «ждёт доли», как сразу после зачисления (количество =
/// запись депозита); прочие — копия из алерта как есть. Чистое. Ошибок нет.
pub fn for_probe(copy: &Deal, kind: Kind) -> Deal {
    let mut d = copy.clone();
    if let Some(c) = d.credit.as_deref_mut()
        && matches!(kind, Kind::Zero | Kind::Short)
    {
        (c.share, c.basis, c.rest, c.reread) = (None, None, None, None);
        d.qty = c.record;
    }
    d
}

/// Остановлена, ждёт доли и не выясняется после перезапуска (restart_resolve.rs). Ошибок нет.
pub fn waits(d: &Deal) -> bool {
    d.step == Step::Halted && cf::pending(d) && !super::restart_resolve::resolving(&d.id)
}
