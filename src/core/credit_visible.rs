//! Файл: core/credit_visible.rs
//! Что делает: решение 522 — ожидание видимости депозита в балансе биржи до закрепления доли сделки (решение 413).
//! Живой случай MCRT 12.12 (HTX): депозит зачислен по статусу, а REST баланса ещё 3.7+ с показывал пыль — доля сделки
//! закрепилась пылью. Развилка — одна вставка в remain_fact.rs (reconcile_as, после успешного чтения факта и учёта
//! других тем же снимком, до закрепления доли):
//! - не биржа, сделка не ждёт доли, кнопка или ручное действие человека (Unread::Button, risk_count::is_manual),
//!   настройка transfer.credit_visible_wait_ms не задана ТОЧНО на площадке (значение системы и монеты не читается),
//!   замер неоднозначен (input().unclear) или депозит уже виден — те же факт и учёт других, без ожидания и без единой
//!   строки (поведение байт в байт прежнее);
//! - «виден» = !credit_split::split(credit_apply::input(..)).over — тот же расчёт, что решает долю (пул ≥ записи
//!   ждущих × (1 − ожидаемое удержание) × (1 − допуск)); новой формулы нет;
//! - не виден — строка хронологии, запись сделки (ledger::save, как fact_wait.rs), отметка (шаг, время записи) из своей
//!   записи; ждём событие баланса этой монеты (credit_visible_wake.rs) или опрос venue.status_poll_ms — что раньше, и
//!   перечитываем факт тем же чтением (remain_read::read_with, замок счёта берётся и отпускается внутри). Виден —
//!   новые факт и учёт других; предел вышел — последний факт и Warn core.credit_fact с цифрами, дальше как без
//!   настройки, и сторож после предела (credit_visible_watch.rs); сделку тронул человек — None.
//!
//! Кто вызывает: core/remain_fact.rs (reconcile_as).
//! От чего зависит: credit_apply.rs, credit_split.rs, credit_fact.rs, credit_alert.rs, remain_read.rs,
//! credit_visible_wake.rs, credit_visible_watch.rs, ledger.rs, risk_count.rs, trade_ops.rs, engine.rs, deps.rs.
//! Настройки: transfer.credit_visible_wait_ms (только область площадки), venue.status_poll_ms (существующая).

use std::time::Duration;

use rust_decimal::Decimal;
use tokio::time::{Instant, sleep, sleep_until};

use crate::gateway::contract::VenueKind;
use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::credit_alert::Unread;
use super::deal::Deal;
use super::engine::{Core, lk};
use super::remain_others::Others;

/// Имя настройки предела ожидания.
pub const SETTING: &str = "transfer.credit_visible_wait_ms";

/// Что делает: предел ожидания площадки сделки — только точная область площадки. Принимает: ядро, сделку.
/// Возвращает: мс; None — не задана или 0. Ошибок нет.
fn limit_ms(core: &Core, deal: &Deal) -> Option<u64> {
    core.inner
        .deps
        .settings
        .get_exact(SETTING, &Scope::Venue(deal.at.0.clone()))
        .and_then(|v| v.as_u64())
        .filter(|ms| *ms > 0)
}

/// Что делает: виден ли депозит своей ждущей (тот же расчёт доли). Принимает: ядро, сделку, факт, других.
/// Возвращает: (виден, неоднозначно). Ошибок нет.
fn seen(core: &Core, deal: &Deal, fact: Decimal, o: &Others) -> (bool, bool) {
    let i = super::credit_apply::input(core, deal, fact, o);
    (!super::credit_split::split(&i).over, i.unclear)
}

/// Что делает: развилка решения 522 (шапка). Принимает: ядро, сделку, прочитанный факт, учёт других, поведение.
/// Возвращает: Some(факт, другие) — вести дальше (те же или перечитанные); None — сделку взял человек. Ошибок нет.
pub async fn gate(
    core: &Core,
    deal: &mut Deal,
    fact: Decimal,
    others: Others,
    mode: Unread,
) -> Option<(Decimal, Others)> {
    let cex = super::trade_ops::kind(core, &deal.at) == Ok(VenueKind::Cex);
    if !cex || !super::credit_fact::pending(deal) {
        return Some((fact, others));
    }
    if mode == Unread::Button || super::risk_count::is_manual() {
        return Some((fact, others));
    }
    let Some(limit) = limit_ms(core, deal) else {
        return Some((fact, others));
    };
    let (visible, unclear) = seen(core, deal, fact, &others);
    if unclear || visible {
        return Some((fact, others));
    }
    Box::pin(wait(core, deal, fact, others, limit)).await
}

/// Что делает: ожидание и перечитывание (шапка). Принимает: ядро, сделку, последний факт, других, предел мс.
/// Возвращает: как gate. Ошибок нет: ошибка чтения — остаёмся на последнем прочитанном факте.
async fn wait(
    core: &Core,
    deal: &mut Deal,
    fact: Decimal,
    others: Others,
    limit: u64,
) -> Option<(Decimal, Others)> {
    let Some(slot) = super::credit_visible_wake::register(&deal.at, deal.held_asset(), &deal.id)
    else {
        let t = format!(
            "{}: ожидание видимости депозита уже идёт — без второго (решение 522)",
            deal.id
        );
        log(core, deal, Level::Warn, t);
        return Some((fact, others));
    };
    let poll = super::credit_alert::wait_ms(core, &deal.at);
    let by = poll.map_or_else(
        || "событие баланса".to_string(),
        |p| format!("событие баланса или опрос {p} мс"),
    );
    deal.note(format!(
        "Депозит ещё не виден в балансе {} — ждём не дольше {limit} мс: {by} (решение 522)",
        deal.at.0
    ));
    Box::pin(super::ledger::save(core, deal)).await;
    // Отметка — из своей записи (как fact_wait.rs): ledger::save кладёт в учёт памяти эту же запись.
    let mark = Some((deal.step, deal.updated_at));
    let start = Instant::now();
    let until = start + Duration::from_millis(limit);
    let (mut fact, mut others) = (fact, others);
    let (mut events, mut polls) = (0u32, 0u32);
    let mut notified = Box::pin(slot.n.notified());
    notified.as_mut().enable();
    loop {
        let tick = async {
            match poll {
                Some(ms) => sleep(Duration::from_millis(ms)).await,
                None => std::future::pending::<()>().await,
            }
        };
        let by_event = tokio::select! {
            _ = &mut notified => true,
            _ = tick => false,
            _ = sleep_until(until) => break,
        };
        if lk(&core.inner.deals)
            .get(&deal.id)
            .map(|d| (d.step, d.updated_at))
            != mark
        {
            let t = format!(
                "{}: сделку взял человек — ожидание видимости депозита прекращено",
                deal.id
            );
            log(core, deal, Level::Info, t);
            return None;
        }
        if by_event {
            events += 1
        } else {
            polls += 1
        }
        // Новый сигнал — до чтения: событие во время чтения не теряется.
        notified = Box::pin(slot.n.notified());
        notified.as_mut().enable();
        let (r, o) = Box::pin(super::remain_read::read_with(core, deal, false)).await;
        if let Ok(f) = r {
            (fact, others) = (f, o);
        }
        if seen(core, deal, fact, &others).0 {
            let how = if by_event {
                "по событию"
            } else {
                "по опросу"
            };
            let ms = start.elapsed().as_millis();
            deal.note(format!(
                "Депозит виден в балансе через {ms} мс ({how}) — решение 522"
            ));
            return Some((fact, others));
        }
        if Instant::now() >= until {
            break;
        }
    }
    let mut t =
        super::credit_visible_text::timeout(core, deal, fact, &others, limit, (events, polls));
    let i = super::credit_apply::input(core, deal, fact, &others);
    let armed = super::credit_visible_watch::Armed {
        snap: deal.clone(),
        record: super::credit_fact::here(deal).map_or(deal.qty, |c| c.record),
        pool: super::credit_split::split(&i).pool,
    };
    if let Some(s) = super::credit_visible_watch::arm(core, armed) {
        t.push_str(&format!(
            "; бот слушает счёт в фоне не дольше {s} с (transfer.max_time_s)"
        ));
    }
    deal.note(t.clone());
    log(core, deal, Level::Warn, t);
    Some((fact, others))
}

/// Что делает: строка журнала core.credit_fact фоном (сделка не ждёт журнал). Принимает: ядро, сделку, уровень, текст.
/// Ошибок нет.
fn log(core: &Core, deal: &Deal, level: Level, text: String) {
    let (c, v) = (core.clone(), deal.at.0.clone());
    tokio::spawn(async move {
        c.inner
            .deps
            .log(level, "core.credit_fact", Some(&v), text, None)
            .await;
    });
}
