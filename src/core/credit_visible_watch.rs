//! Файл: core/credit_visible_watch.rs
//! Что делает: решение 522, часть «после предела». Ожидание видимости депозита (credit_visible.rs) вышло по пределу —
//! дальше прежний путь (доля по последнему факту, часто пыль, затем алерт человеку). Сторож в памяти (одна фоновая
//! задача на сделку) слушает счёт не дольше transfer.max_time_s (по площадке и монете; не задана — сторожа нет):
//! событие баланса монеты (credit_visible_wake::listen) или опрос venue.status_poll_ms. Возвращает сделку в работу
//! ОДИН раз, только если:
//! - сделка ждёт человека (WaitingHuman) с алертом этой сделки без восстановления баланса (balance_recovery не трогаем);
//! - отпечаток алерта (id, причина, ошибка, попытки) тот же, что при первом виде; человек сделку не трогал (явная
//!   отметка human() из commands.rs — любая команда, где есть ID сделки или её алерта);
//! - копия сделки из алерта — «наша» (credit_recover_kind::ours): та же запись депозита, доля 0, короткая или с остатком;
//! - очередь зачислений покрыта, а на счёте нет необъяснённых монет (credit_recover_try::attempt — общая попытка с кругом
//!   сверки, решение 660; раньше — прибавка пула с момента взвода не больше записи). Есть — чужие монеты, Warn, снят.
//!
//! Захват алерта — проверка и удаление под одним замком. Возврат — credit_visible_resume.rs. Шаги Closed,
//! TakenOver, Halted, нет сделки или алерта, отметка человека, предел — сторож снят, сделка не тронута. После предела и
//! перезапуска сделку дорешает круг сверки (credit_recover.rs).
//! Отметка человека (HUMAN) — общая с кругом сверки: ставится, пока у сделки стоит сторож или идёт встреча круга, и
//! снимается вместе с ними.
//!
//! Кто вызывает: core/credit_visible_text.rs (arm), core/commands.rs (human, в начале run_command),
//! core/credit_recover.rs и core/credit_recover_try.rs (armed, touched, forget, print).
//! От чего зависит: credit_visible_wake.rs, credit_recover_try.rs, credit_recover_kind.rs, credit_recover.rs (ids), credit_alert.rs (wait_ms),
//! engine.rs, settings.
//! Настройки: transfer.max_time_s, venue.status_poll_ms (существующие).

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::core::types::{ManualAction, StuckAlert};
use crate::settings::read::At;

use super::credit_recover_kind::ours;
use super::credit_recover_try::{Tried, attempt};
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// ID сделок со взведённым сторожем.
static WATCH: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// ID сделок, которых коснулся человек, пока стоит сторож.
static HUMAN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Отпечаток алерта: (id, причина, ошибка, попытки).
pub type Print = (String, Option<String>, Option<String>, u32);

/// Что делает: отпечаток алерта. Ошибок нет.
pub fn print(a: &StuckAlert) -> Print {
    (a.id.clone(), a.reason.clone(), a.error.clone(), a.attempts)
}

/// Взвод: снимок сделки, ещё ждущей доли, и ничьи монеты счёта при взводе (credit_foreign::seen_before: депозита среди них
/// ещё нет; снимка посторонних нет — это и есть посторонние, credit_foreign::unexplained).
pub struct Armed {
    pub snap: Deal,
    pub before: Decimal,
}

/// Что делает: стоит ли сторож у сделки. Принимает: ID. Возвращает: да/нет. Ошибок нет.
pub fn armed(id: &str) -> bool {
    lk(&WATCH).contains(id)
}

/// Что делает: касался ли сделки человек, пока её ведёт сторож или круг сверки. Принимает: ID. Ошибок нет.
pub fn touched(id: &str) -> bool {
    lk(&HUMAN).contains(id)
}

/// Что делает: снимает отметку человека (круг сверки начал встречу заново или сделка больше не кандидат); стоит
/// сторож — отметка его, остаётся. Принимает: ID. Ошибок нет.
pub fn forget(id: &str) {
    if !armed(id) {
        lk(&HUMAN).remove(id);
    }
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

/// Что делает: явная отметка человека (шапка) — до исполнения любой команды, где есть ID сделки или её алерта
/// (просмотр цены — не команда). Принимает: ядро, действие. Ошибок нет; сторожей и встреч круга нет — ничего.
pub fn human(core: &Core, action: &ManualAction) {
    let mut ids: HashSet<String> = lk(&WATCH).clone();
    ids.extend(super::credit_recover::ids());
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
        let mem = lk(&core.inner.deals).get(&id).cloned();
        let Some(mem) = mem else { return };
        match mem.step {
            Step::WaitingHuman => {}
            Step::Closed | Step::TakenOver | Step::Halted => return,
            _ => continue,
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
        let cap = super::credit_queue::enough(core, &a.snap);
        let kind = lk(&core.inner.alerts)
            .get(&alert.id)
            .and_then(|(x, copy)| ours(copy, x, &mem, cap));
        let Some(kind) = kind else { return };
        match Box::pin(attempt(core, &id, kind, &print(&alert), a.before)).await {
            Tried::Done | Tried::Stop => return,
            Tried::NotYet => {}
        }
    }
}
