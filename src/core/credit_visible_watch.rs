//! Файл: core/credit_visible_watch.rs
//! Что делает: решение 522, часть «после предела». Ожидание видимости депозита (credit_visible.rs) вышло по пределу —
//! дальше прежний путь (доля по последнему факту, часто пыль, затем алерт человеку). Сторож в памяти (одна фоновая
//! задача на сделку) слушает счёт не дольше transfer.max_time_s (по площадке и монете; не задана — сторожа нет):
//! событие баланса монеты (credit_visible_wake::listen) или опрос venue.status_poll_ms. Возвращает сделку в работу
//! ОДИН раз, только если:
//! - сделка ждёт человека (WaitingHuman) с алертом этой сделки без восстановления баланса (balance_recovery не трогаем);
//! - отпечаток алерта (id, причина, ошибка, попытки) тот же, что при первом виде; человек сделку не трогал (явная
//!   отметка human() из commands.rs — любая команда, где есть ID сделки или её алерта);
//! - копия сделки из алерта — «наша»: та же запись депозита, доля меньше записи × (1 − удержание) × (1 − допуск),
//!   количество не больше доли;
//! - депозит виден тем же расчётом доли (снимок сделки, ещё ждущей доли, и живой учёт других; !split(input).over), а
//!   прибавка пула с момента взвода ≤ записи × (1 + допуск) — больше записи: чужие монеты, не возвращаем (Warn).
//!
//! Захват алерта — проверка и удаление под одним lk(alerts). Возврат — credit_visible_resume.rs. Шаги Closed,
//! TakenOver, Halted, нет сделки или алерта, отметка человека, предел — сторож снят, сделка не тронута. Перезапуск —
//! сторожа нет (как без него).
//!
//! Кто вызывает: core/credit_visible.rs (arm), core/commands.rs (human, в начале run_command).
//! От чего зависит: credit_visible_wake.rs, credit_visible_resume.rs, remain_read.rs, credit_apply.rs, credit_split.rs,
//! credit_alert.rs (wait_ms), engine.rs, deps.rs, settings.
//! Настройки: transfer.max_time_s, venue.status_poll_ms (существующие).

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::core::types::{ManualAction, StuckAlert};
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// ID сделок со взведённым сторожем.
static WATCH: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// ID сделок, которых коснулся человек, пока стоит сторож.
static HUMAN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Отпечаток алерта: (id, причина, ошибка, попытки).
type Print = (String, Option<String>, Option<String>, u32);

fn print(a: &StuckAlert) -> Print {
    (a.id.clone(), a.reason.clone(), a.error.clone(), a.attempts)
}

/// Взвод: снимок сделки, ещё ждущей доли, и пул ждущих при взводе.
pub struct Armed {
    pub snap: Deal,
    pub record: Decimal,
    pub pool: Decimal,
}

/// Что делает: стоит ли сторож у сделки. Принимает: ID. Возвращает: да/нет. Ошибок нет.
pub fn armed(id: &str) -> bool {
    lk(&WATCH).contains(id)
}

/// Что делает: предел слушания — transfer.max_time_s по площадке и монете. Возвращает: секунды; None — не задана.
fn limit_s(core: &Core, d: &Deal) -> Option<u64> {
    let coin = super::coin_key::scope_id(&d.direction.asset);
    let at = At {
        venue: Some(&d.at.0),
        coin: Some(&coin),
    };
    core.inner
        .deps
        .settings
        .integer("transfer.max_time_s", at)
        .ok()
}

/// Что делает: взводит сторож (шапка). Принимает: ядро, взвод. Возвращает: предел в секундах; None — не взведён
/// (transfer.max_time_s не задана или сторож уже стоит). Ошибок нет.
pub fn arm(core: &Core, a: Armed) -> Option<u64> {
    let max = limit_s(core, &a.snap)?;
    if !lk(&WATCH).insert(a.snap.id.clone()) {
        return None;
    }
    let c = core.clone();
    tokio::spawn(async move {
        let id = a.snap.id.clone();
        Box::pin(run(&c, a, max)).await;
        lk(&WATCH).remove(&id);
        lk(&HUMAN).remove(&id);
    });
    Some(max)
}

/// Что делает: явная отметка человека (шапка) — до исполнения любой команды. Принимает: ядро, действие. Ошибок нет;
/// сторожей нет — ничего (без await, без записи).
pub fn human(core: &Core, action: &ManualAction) {
    let ids: Vec<String> = lk(&WATCH).iter().cloned().collect();
    if ids.is_empty() {
        return;
    }
    let text = serde_json::to_string(action).unwrap_or_default();
    let alerts: Vec<(String, String)> = lk(&core.inner.alerts)
        .values()
        .map(|(a, _)| (a.id.clone(), a.deal_id.clone()))
        .collect();
    for id in ids {
        let by_alert = alerts
            .iter()
            .any(|(a, d)| *d == id && text.contains(a.as_str()));
        if text.contains(id.as_str()) || by_alert {
            lk(&HUMAN).insert(id);
        }
    }
}

/// Что делает: копия сделки из алерта — «наша» (шапка). Принимает: копию, взвод, порог доли. Ошибок нет.
fn eligible(dc: &Deal, a: &Armed, cap: Decimal) -> bool {
    let Some(c) = dc.credit.as_deref() else {
        return false;
    };
    c.record == a.record && c.share.is_some_and(|s| s < cap && dc.qty <= s)
}

/// Что делает: цикл сторожа (шапка). Принимает: ядро, взвод, предел с. Ошибок нет.
async fn run(core: &Core, a: Armed, max: u64) {
    let id = a.snap.id.clone();
    let n = super::credit_visible_wake::listen(&a.snap.at, a.snap.held_asset());
    let poll = super::credit_alert::wait_ms(core, &a.snap.at).unwrap_or(max * 1000);
    let until = Instant::now() + Duration::from_secs(max);
    let mut seen: Option<Print> = None;
    loop {
        let notified = n.notified();
        tokio::select! {
            _ = notified => {}
            _ = tokio::time::sleep(Duration::from_millis(poll)) => {}
            _ = tokio::time::sleep_until(until) => return,
        }
        if lk(&HUMAN).contains(&id) {
            return;
        }
        let step = lk(&core.inner.deals).get(&id).map(|d| d.step);
        match step {
            Some(Step::WaitingHuman) => {}
            Some(Step::Closed | Step::TakenOver | Step::Halted) | None => return,
            Some(_) => continue,
        }
        let alert = lk(&core.inner.alerts)
            .values()
            .find(|(x, _)| x.deal_id == id)
            .map(|(x, _)| x.clone());
        let Some(alert) = alert.filter(|x| x.balance_recovery.is_none()) else {
            return;
        };
        if *seen.get_or_insert_with(|| print(&alert)) != print(&alert) {
            return;
        }
        let (r, o) = Box::pin(super::remain_read::read_with(core, &a.snap, false)).await;
        let Ok(f) = r else { continue };
        let i = super::credit_apply::input(core, &a.snap, f, &o);
        let sp = super::credit_split::split(&i);
        if sp.over {
            continue;
        }
        let hundred = Decimal::ONE_HUNDRED;
        let gain = sp.pool - a.pool;
        if gain > a.record * (Decimal::ONE + i.tol_pct / hundred) {
            let t = format!(
                "{id}: прибавка на счёте {gain} больше записи депозита {} — чужие монеты, сделка не возвращается \
                 (решение 522)",
                a.record
            );
            Box::pin(core.inner.deps.log(
                Level::Warn,
                "core.credit_fact",
                Some(&a.snap.at.0),
                t,
                None,
            ))
            .await;
            return;
        }
        let keep = (Decimal::ONE - i.hold_pct / hundred).max(Decimal::ZERO);
        let cap = a.record * keep * (Decimal::ONE - i.tol_pct / hundred);
        let taken = {
            let mut al = lk(&core.inner.alerts);
            let ok = al.get(&alert.id).is_some_and(|(x, dc)| {
                print(x) == print(&alert)
                    && x.balance_recovery.is_none()
                    && eligible(dc, &a, cap)
                    && !lk(&HUMAN).contains(&id)
            });
            if ok { al.remove(&alert.id) } else { None }
        };
        let Some(taken) = taken else { return };
        if Box::pin(super::credit_visible_resume::resume(core, taken, &a, gain)).await {
            return;
        }
    }
}
