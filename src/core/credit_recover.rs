//! Файл: core/credit_recover.rs
//! Что делает: решение 660 — круг сверки дорешает сделки, чья доля зачисления осталась 0, короткой или с остатком из-за
//! раннего снимка баланса (инцидент GTAI 24.12.2026: ждущая доли держала тихий момент счёта, а сама без человека не
//! выходила — взаимная блокировка). Сторож после предела (credit_visible_watch.rs) живёт до transfer.max_time_s и
//! только в памяти; круг сверки работает и после него, и после перезапуска.
//! - Кандидаты биржи: ждут человека с «нашим» алертом (credit_recover_kind::ours) без ошибки продажи; остановлены и ждут
//!   доли. Со взведённым сторожем — его дело, пропускаем.
//! - Базовое поведение «вторая встреча»: сделка берётся, только если следующий круг увидел её с тем же отпечатком (шаг,
//!   время записи, алерт, вид) — второе независимое наблюдение подтвердило первое.
//! - До замка и запроса баланса — отбор по балансу, который круг сверки уже прочитал: монет не хватает — ничего.
//! - Человек коснулся сделки (credit_visible_watch::human) — с этим отпечатком не берём; отпечаток сменился — встреча
//!   начинается заново, отметка снята. Отметки не вечные: сделка больше не кандидат — забыта. Отказ «чужие монеты» — до
//!   смены отпечатка, без повторных строк.
//!
//! Порядок попыток: Zero и Halted по времени зачисления, затем Short, Rest, Stale. В reconcile.rs стоит ДО
//! credit_rest_park::round: решённая здесь ждущая сразу освобождает тихий момент.
//! Кто вызывает: core/reconcile.rs (round), credit_visible_watch.rs (ids), tests/credit_recover_660*.rs.
//! От чего зависит: credit_recover_try.rs, credit_recover_kind.rs, credit_queue.rs, credit_rest_lock.rs (preview), credit_visible_watch.rs,
//! remain_others.rs, reconcile_key.rs, engine.rs.
//! Настройки: нет (число встреч — базовое поведение, а не порог).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{Balance, StuckAlert, VenueId};
use crate::gateway::contract::{Venue, VenueKind};

use super::credit_recover_kind::{Kind, for_probe, ours, waits};
use super::credit_recover_try::{Tried, attempt};
use super::credit_visible_watch::{self as watch, Print};
use super::deal::{Deal, Step};
use super::engine::{Core, lk};

/// Отпечаток встречи: шаг, время записи, алерт (у остановленной — нет), вид.
type Mark = (Step, DateTime<Utc>, Option<Print>, Kind);

/// Встреченная сделка: биржа, отпечаток, отказано при этом отпечатке.
struct Met {
    venue: VenueId,
    mark: Mark,
    stopped: bool,
}

/// Встречи прошлых кругов: ID → встреча.
static CAND: LazyLock<Mutex<HashMap<String, Met>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Кандидат этого круга: вид, отпечаток, сделка для расчёта (Zero, Short — «ждёт доли»; Rest — копия из алерта).
struct Cand {
    kind: Kind,
    mark: Mark,
    deal: Deal,
}

/// ID встреченных сделок — для отметки человека (credit_visible_watch::human). Ошибок нет.
pub fn ids() -> Vec<String> {
    lk(&CAND).keys().cloned().collect()
}

/// Забыть встречу и отметку человека. Ошибок нет.
fn forget(id: &str) {
    lk(&CAND).remove(id);
    watch::forget(id);
}

/// Что делает: кандидаты биржи по памяти (шапка), по порядку попыток. Принимает: ядро, биржу. Ошибок нет.
fn list(core: &Core, v: &VenueId) -> Vec<Cand> {
    let deals: Vec<Deal> = lk(&core.inner.deals)
        .values()
        .filter(|d| &d.at == v && d.credit.is_some())
        .filter(|d| matches!(d.step, Step::Halted | Step::WaitingHuman))
        .cloned()
        .collect();
    let alerts: HashMap<String, (StuckAlert, Deal)> = lk(&core.inner.alerts)
        .values()
        .map(|x| (x.0.deal_id.clone(), x.clone()))
        .collect();
    let mut out = Vec::new();
    for d in deals.into_iter().filter(|d| !watch::armed(&d.id)) {
        let step = (d.step, d.updated_at);
        if waits(&d) {
            let mark = (step.0, step.1, None, Kind::Halted);
            out.push(Cand {
                kind: Kind::Halted,
                mark,
                deal: d,
            });
            continue;
        }
        let Some((a, copy)) = alerts.get(&d.id).filter(|x| x.0.error.is_none()) else {
            continue;
        };
        let cap = super::credit_queue::enough(core, &d);
        if let Some(kind) = ours(copy, a, &d, cap) {
            let deal = for_probe(copy, kind);
            let mark = (step.0, step.1, Some(watch::print(a)), kind);
            out.push(Cand { kind, mark, deal });
        }
    }
    let first = |k: Kind| if k == Kind::Halted { Kind::Zero } else { k };
    out.sort_by_key(|c| (first(c.kind), super::credit_queue::key(&c.deal)));
    out
}

/// Что делает: вторая ли это встреча с тем же отпечатком. Первая или отпечаток сменился — запоминает (отметка человека
/// снята). Возвращает: true — можно пробовать. Ошибок нет.
fn again(v: &VenueId, c: &Cand) -> bool {
    let known = lk(&CAND)
        .get(&c.deal.id)
        .filter(|m| m.mark == c.mark)
        .map(|m| m.stopped);
    if let Some(stopped) = known {
        return !stopped && !watch::touched(&c.deal.id);
    }
    watch::forget(&c.deal.id);
    let met = Met {
        venue: v.clone(),
        mark: c.mark.clone(),
        stopped: false,
    };
    lk(&CAND).insert(c.deal.id.clone(), met);
    false
}

/// Что делает: хватает ли монет по балансу круга `t` — дешёвый отбор без замка и запроса. Ошибок нет.
fn likely(core: &Core, v: &VenueId, c: &Cand, t: Decimal) -> bool {
    let o = super::remain_others::on_account(core, &c.deal, v);
    match c.kind {
        Kind::Stale => true,
        Kind::Rest => {
            super::credit_rest_lock::preview(core, &c.deal, t, &o).is_ok_and(|q| q > c.deal.qty)
        }
        _ => super::credit_queue::split_for(core, &c.deal, t, &o, false).is_some(),
    }
}

/// Что делает: круг дорешения (шапка). Принимает: ядро, биржу, её шлюз и балансы, прочитанные этим кругом сверки.
/// Ошибок нет.
pub async fn round(core: &Core, v: &VenueId, gw: &dyn Venue, rows: &[Balance]) {
    let found = list(core, v);
    let gone: Vec<String> = lk(&CAND)
        .iter()
        .filter(|(id, m)| &m.venue == v && !found.iter().any(|c| &c.deal.id == *id))
        .map(|(id, _)| id.clone())
        .collect();
    gone.iter().for_each(|id| forget(id));
    for c in found {
        if !again(v, &c) {
            continue;
        }
        let key = super::reconcile_key::key(core, c.deal.asset_at(v), v);
        let t = super::reconcile_key::total(VenueKind::Cex, gw, rows, &key).await;
        if !t.is_ok_and(|t| likely(core, v, &c, t)) {
            continue;
        }
        let id = &c.deal.id;
        let print = c.mark.2.clone().unwrap_or_default();
        match Box::pin(attempt(core, id, c.kind, &print, Decimal::ZERO)).await {
            Tried::Done => forget(id),
            Tried::NotYet => {}
            Tried::Stop => {
                if let Some(m) = lk(&CAND).get_mut(id) {
                    m.stopped = true;
                }
            }
        }
    }
}
