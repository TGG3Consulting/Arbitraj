//! Файл: core/credit_decide.rs
//! Что делает: решение 660 — единственный владелец решения «доля ждущей сделки». Чтение баланса, учёт других, расчёт
//! (credit_queue::split_for) и запись доли в учёт памяти (credit_apply::decide) выполняются под одним исключительным
//! замком счёта (remain_read::with_fact): между снимком и записью не вклинится ни продажа, ни решение другой сделки —
//! поэтому одни монеты двум сделкам не достаются. Раньше замок отпускался после чтения, а доля писалась уже без него:
//! для пропорции порядок был не важен, для очереди — важен.
//! Под замком — только расчёт и запись в память, без ожиданий: журнал, Telegram и база — после него
//! (credit_apply_report.rs); ожидание депозита (до 90 с) идёт вне замка (credit_visible.rs).
//! Сторож исходников — tests/credit_decide_owner_guard.rs.
//! Кто вызывает: credit_visible.rs (settle), credit_recover_try.rs (остановленная ждёт доли), remain_fact.rs
//! (apply_fact → given; рабочий код её не зовёт — только тесты).
//! От чего зависит: remain_read.rs, credit_queue.rs, credit_apply.rs, credit_lock.rs, remain_others.rs, engine.rs.
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use super::credit_apply_report::Report;
use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::remain_others::Others;

/// Отметка записи сделки в памяти: (шаг, время изменения). Изменилась — сделку взял человек.
pub type Mark = (Step, DateTime<Utc>);

/// Итог под замком.
pub enum Decided {
    /// Доля решена (или 0 — монет для сделки нет): отчёт — после замка.
    Done(Report),
    /// Очередь не покрыта — ждать, ничего не записано.
    NotYet,
    /// Баланс не прочитан — причина.
    Unread(String),
    /// Запись в памяти изменилась (guard) — сделку взял человек, ничего не записано.
    Taken,
}

/// Что делает: читает факт и решает долю под замком счёта (шапка). Принимает: ядро, сделку (ждёт доли), last — ждать
/// больше нельзя, guard — отметка, с которой сверить память. Возвращает: итог, факт (или ошибку чтения), учёт других.
/// Ошибок нет.
pub async fn locked(
    core: &Core,
    deal: &mut Deal,
    last: bool,
    guard: Option<Mark>,
) -> (Decided, Result<Decimal, String>, Others) {
    let probe = deal.clone();
    Box::pin(super::remain_read::with_fact(core, &probe, |r, o| {
        let d = decide_in(core, deal, &r, &o, last, guard);
        (d, r, o)
    }))
    .await
}

/// Что делает: решение по заданному факту — для apply_fact (проверка на записях учёта без площадок): замок счёта
/// берётся здесь, учёт других — под ним, ждать нельзя. Принимает: ядро, сделку, факт. Возвращает: итог, учёт других.
/// Ошибок нет.
pub async fn given(core: &Core, deal: &mut Deal, fact: Decimal) -> (Decided, Others) {
    let g = super::credit_lock::fact(&deal.at, deal.held_asset()).await;
    let o = super::remain_others::on_account(core, deal, &deal.at);
    let d = decide_in(core, deal, &Ok(fact), &o, true, None);
    drop(g);
    (d, o)
}

/// Что делает: тело решения под замком счёта; именованная функция — её видит сторож tests/core_lock_reentry_guard.rs
/// (замок сделок при вызове расчёта не держится). Принимает: ядро, сделку, факт или ошибку, других, last, guard.
/// Возвращает: Decided. Ошибок нет.
pub fn decide_in(
    core: &Core,
    deal: &mut Deal,
    r: &Result<Decimal, String>,
    o: &Others,
    last: bool,
    guard: Option<Mark>,
) -> Decided {
    let now = lk(&core.inner.deals)
        .get(&deal.id)
        .map(|d| (d.step, d.updated_at));
    if guard.is_some() && now != guard {
        return Decided::Taken;
    }
    let fact = match r {
        Ok(f) => *f,
        Err(e) => return Decided::Unread(e.clone()),
    };
    let Some(sp) = super::credit_queue::split_for(core, deal, fact, o, last) else {
        return Decided::NotYet;
    };
    // Факт этой сделки прочитан — отметка «исход продажи неизвестен» снята (решение 413, С-7).
    deal.sale_unsure = false;
    Decided::Done(super::credit_apply::decide(core, deal, fact, o, &sp))
}
