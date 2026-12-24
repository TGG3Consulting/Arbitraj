//! Файл: core/credit_visible.rs
//! Что делает: доля ждущей сделки на бирже перед продажей или выводом (решение 660) и ожидание видимости депозита в
//! балансе (решение 522). Живые случаи: MCRT 12.12 (HTX) — депозит зачислен по статусу, а REST баланса ещё 3.7+ с
//! показывал пыль, доля закрепилась пылью; GTAI 24.12 (Gate) — три зачисления подряд: ожидание пропускалось из-за
//! соседних сделок, и каждая брала долю из чужих монет. settle:
//! - чтение, расчёт и запись доли — credit_decide::locked под одним замком счёта;
//! - очередь зачислений покрыта (credit_queue::split_for: монет хватает сделке и всем, кто зачислен раньше) — доля
//!   сразу, одно чтение, ни одной строки 522;
//! - не покрыта — ждём событие баланса этой монеты (credit_visible_wake.rs) или опрос venue.status_poll_ms, что
//!   раньше, и решаем заново; ожидание — вне замка, другие сделки идут своим ходом;
//! - ждать нельзя (кнопка Unread::Button, ручное действие risk_count::is_manual, transfer.credit_visible_wait_ms не
//!   задана ТОЧНО на площадке) или предел вышел — доля пропорцией по всем ждущим, как в решении 413; по пределу ещё
//!   Warn с цифрами и сторож (credit_visible_text.rs, credit_visible_watch.rs); сделку тронул человек — выход;
//! - баланс не прочитан: первый вывод (Unread::Wait) — ожидание читаемости (fact_wait.rs), затем снова решение под
//!   замком; прочие — credit_alert::unread.
//!
//! Кто вызывает: core/remain_fact.rs (reconcile_as).
//! От чего зависит: credit_decide.rs, credit_queue.rs, credit_apply_report.rs, credit_alert.rs, fact_wait.rs,
//! credit_visible_wake.rs, credit_visible_text.rs, ledger.rs, risk_count.rs, engine.rs, deps.rs.
//! Настройки: transfer.credit_visible_wait_ms (только область площадки), venue.status_poll_ms (существующая).

use std::time::Duration;

use tokio::time::{Instant, sleep, sleep_until};

use crate::settings::scope::Scope;
use crate::storage::journal::Level;

use super::credit_alert::Unread;
use super::credit_apply_report::Report;
use super::credit_decide::{Decided, Mark, locked};
use super::credit_visible_text::log;
use super::deal::Deal;
use super::engine::Core;
use super::fact_wait::Waited;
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

/// Что делает: доля ждущей сделки (шапка). Принимает: ядро, сделку (биржа, ждёт доли), поведение при непрочитанном
/// балансе. Возвращает: true — доля есть, вести дальше; false — алерт человеку, режим застрявшей монеты или сделку
/// взял человек. Ошибок нет.
pub async fn settle(core: &Core, deal: &mut Deal, mode: Unread) -> bool {
    let limit = if mode == Unread::Button || super::risk_count::is_manual() {
        None
    } else {
        limit_ms(core, deal)
    };
    loop {
        let (d, _, o) = Box::pin(locked(core, deal, limit.is_none(), None)).await;
        let e = match (d, limit) {
            (Decided::Done(r), _) => return finish(core, deal, &o, r).await,
            (Decided::NotYet, Some(ms)) => return Box::pin(wait(core, deal, ms, mode)).await,
            // Без предела решение окончательное (last) — NotYet не бывает; Taken — только при отметке guard.
            (Decided::NotYet, None) | (Decided::Taken, _) => return false,
            (Decided::Unread(e), _) => e,
        };
        warn_unread(core, deal, &e);
        if mode != Unread::Wait {
            return Box::pin(super::credit_alert::unread(core, deal, &e, mode)).await;
        }
        match Box::pin(super::fact_wait::first(core, deal, e, o)).await {
            Waited::Gone => return false,
            // Прочитано — долю решает только чтение под замком: снова сначала.
            Waited::Read(Ok(_), _) => {}
            Waited::Read(Err(e), _) => {
                return Box::pin(super::credit_alert::unread(core, deal, &e, mode)).await;
            }
        }
    }
}

/// Что делает: ожидание видимости депозита (шапка). Принимает: ядро, сделку, предел мс, поведение. Возвращает: как
/// settle. Ошибок нет: баланс не прочитан во время ожидания — ждём дальше.
async fn wait(core: &Core, deal: &mut Deal, limit: u64, mode: Unread) -> bool {
    let Some(slot) = super::credit_visible_wake::register(&deal.at, deal.held_asset(), &deal.id)
    else {
        let t = format!(
            "{}: ожидание видимости депозита уже идёт — без второго (решение 522)",
            deal.id
        );
        log(core, deal, Level::Warn, t);
        return last(core, deal, None, mode, None).await;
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
        let how = tokio::select! {
            _ = &mut notified => { events += 1; "по событию" }
            _ = tick => { polls += 1; "по опросу" }
            _ = sleep_until(until) => break,
        };
        // Новый сигнал — до чтения: событие во время чтения не теряется.
        notified = Box::pin(slot.n.notified());
        notified.as_mut().enable();
        let (d, _, o) = Box::pin(locked(core, deal, false, mark)).await;
        match d {
            Decided::Done(r) => {
                let ms = start.elapsed().as_millis();
                deal.note(format!(
                    "Депозит виден в балансе через {ms} мс ({how}) — решение 522"
                ));
                return finish(core, deal, &o, r).await;
            }
            Decided::Taken => return taken(core, deal),
            Decided::NotYet | Decided::Unread(_) => {}
        }
        if Instant::now() >= until {
            break;
        }
    }
    last(core, deal, mark, mode, Some((limit, (events, polls)))).await
}

/// Что делает: окончательное решение — ждать больше нельзя (пропорция решения 413, если очередь так и не покрыта).
/// Принимает: ядро, сделку, отметку записи, поведение, предел с числом (событий, опросов) — None: ждали не мы.
/// Возвращает: как settle. Ошибок нет.
async fn last(
    core: &Core,
    deal: &mut Deal,
    mark: Option<Mark>,
    mode: Unread,
    waited: Option<(u64, (u32, u32))>,
) -> bool {
    let snap = deal.clone();
    let (d, fact, o) = Box::pin(locked(core, deal, true, mark)).await;
    let r = match d {
        Decided::Done(r) => r,
        Decided::Unread(e) => {
            warn_unread(core, deal, &e);
            return Box::pin(super::credit_alert::unread(core, deal, &e, mode)).await;
        }
        Decided::Taken | Decided::NotYet => return taken(core, deal),
    };
    if let (Some((limit, n)), Ok(f)) = (waited, fact)
        && super::credit_queue::split_for(core, &snap, f, &o, false).is_none()
    {
        super::credit_visible_text::expired(core, deal, snap, f, &o, limit, n);
    }
    finish(core, deal, &o, r).await
}

/// Доля решена: отчёт после замка и отметка свежего факта (второй вход подряд не читает). Возвращает: как settle.
async fn finish(core: &Core, deal: &mut Deal, o: &Others, r: Report) -> bool {
    deal.fact_unread = false;
    let ok = Box::pin(super::credit_apply_report::report(core, deal, o, r)).await;
    if ok {
        deal.fact_fresh = Some(Box::new((deal.step, deal.qty, deal.at.clone())));
    }
    ok
}

/// Сделку взял человек — ожидание кончилось, дальше не ведём. Возвращает: false.
fn taken(core: &Core, deal: &Deal) -> bool {
    let t = format!(
        "{}: сделку взял человек — ожидание видимости депозита прекращено",
        deal.id
    );
    log(core, deal, Level::Info, t);
    false
}

/// Строка Warn «баланс не прочитан» (повторы по правилам шлюза уже кончились — remain_read.rs). Ошибок нет.
fn warn_unread(core: &Core, deal: &Deal, e: &str) {
    let t = format!("{}: баланс не прочитан после повторов: {e}", deal.id);
    log(core, deal, Level::Warn, t);
}
