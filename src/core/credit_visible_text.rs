//! Файл: core/credit_visible_text.rs
//! Что делает: решение 522 — предел ожидания видимости депозита вышел: текст с цифрами того же расчёта, что решал долю
//! (решение 660: очередь зачислений — credit_queue.rs), — запись, факт, пул очереди (факт − подтверждённые и резерв −
//! посторонние), записи очереди и сколько их, ожидаемое удержание и допуск, порог (записи × (1 − удержание) × (1 −
//! допуск)), перечитываний (событий, опросов); по строке видно, почему ждали весь предел. Затем взвод сторожа
//! (credit_visible_watch.rs), строка хронологии и журнал core.credit_fact (Warn).
//!
//! Кто вызывает: core/credit_visible.rs (wait).
//! От чего зависит: credit_apply.rs, credit_queue.rs, credit_foreign.rs, credit_split.rs, credit_fact.rs, credit_visible_watch.rs, deps.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::storage::journal::Level;

use super::deal::Deal;
use super::engine::Core;
use super::remain_others::Others;

/// Что делает: строка выхода по пределу. Принимает: ядро, сделку (ещё ждёт доли), последний факт, других, предел мс,
/// (событий, опросов). Возвращает: текст. Ошибок нет.
pub fn timeout(
    core: &Core,
    deal: &Deal,
    fact: Decimal,
    o: &Others,
    limit: u64,
    n: (u32, u32),
) -> String {
    let p = super::credit_queue::parts(core, deal, o);
    let full = super::credit_apply::input(core, deal, fact, o);
    let i = super::credit_queue::prefix(&full, &p.later, p.reserve);
    let sp = super::credit_split::split(&i);
    let hundred = Decimal::ONE_HUNDRED;
    let keep = (Decimal::ONE - i.hold_pct / hundred).max(Decimal::ZERO);
    let tol = Decimal::ONE - i.tol_pct / hundred;
    let record = super::credit_fact::here(deal).map_or(deal.qty, |c| c.record);
    format!(
        "{}: депозит не стал виден в балансе {} за {limit} мс (решение 522): запись {record}, на счёте {fact}, пул ждущих \
         {} (факт − подтверждённые и резерв {} − посторонние {}), записей очереди {} ({} сделок, зачисленных позже — {}), \
         ожидаемое удержание {} %, допуск {} %, порог {}; перечитываний {} (событий {}, опросов {}) — дальше как без \
         настройки (решение 413)",
        deal.id,
        deal.at.0,
        sp.pool,
        i.confirmed,
        sp.outsider,
        sp.records,
        i.pending.len() - p.later.len(),
        p.later.len(),
        i.hold_pct,
        i.tol_pct,
        sp.records * keep * tol,
        n.0 + n.1,
        n.0,
        n.1
    )
}

/// Что делает: предел вышел (шапка): строка, взвод сторожа, хронология, журнал. Принимает: ядро, сделку (доля уже
/// решена), её снимок до решения, последний факт, других, предел мс, (событий, опросов). Ошибок нет.
pub fn expired(
    core: &Core,
    deal: &mut Deal,
    snap: Deal,
    fact: Decimal,
    o: &Others,
    limit: u64,
    n: (u32, u32),
) {
    let mut t = timeout(core, &snap, fact, o, limit, n);
    let before = super::credit_foreign::seen_before(core, &snap, fact, o);
    let armed = super::credit_visible_watch::Armed { snap, before };
    if let Some(s) = super::credit_visible_watch::arm(core, armed) {
        t.push_str(&format!(
            "; бот слушает счёт в фоне не дольше {s} с (transfer.max_time_s)"
        ));
    }
    deal.note(t.clone());
    log(core, deal, Level::Warn, t);
}

/// Что делает: строка журнала core.credit_fact фоном (сделка не ждёт журнал). Принимает: ядро, сделку, уровень, текст.
/// Ошибок нет.
pub fn log(core: &Core, deal: &Deal, level: Level, text: String) {
    let (c, v) = (core.clone(), deal.at.0.clone());
    tokio::spawn(async move {
        c.inner
            .deps
            .log(level, "core.credit_fact", Some(&v), text, None)
            .await;
    });
}
