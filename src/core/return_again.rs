//! Файл: core/return_again.rs
//! Что делает: решение 681 — «Перегон» автомата не состоялся, а вывод доказанно не запрашивался (ожидание чистого счёта вышло,
//! нет адреса, сети, маршрута): один раз выбираем выход заново по свежим ценам, а не продаём сразу здесь без сравнения.
//! - trip / once / unsent / Trip::end — связь relay.rs с переводом на время одного перегона: повторный ли он (тогда чтение счёта получателя одно,
//!   credit_return_base.rs) и дошёл ли перевод до запроса вывода (return_prep.rs not_sent). Записи нет у первого вывода и у кнопки «Продать и перегнать».
//! - allowed: повтор один до состоявшегося перегона (Deal.reselected), и сделка в учёте всё ещё наша.
//! - run: сделка сохраняется застрявшей ДО любых запросов — с этого мига соседи не видят её в пути; дальше обычный «Перегон»
//!   с начала (цены, цели, запас, пороги убытка, пределы перегонов — relay.rs run_as).
//!   Неизвестный исход и отказ площадки сюда не попадают: первый — остановка, второй — продажа здесь по порогу, как раньше.
//!   Решение 682 — rival / recount: сверка перед записью «перевод». Появилась наша сделка на той же цели, которой оценка не видела
//!   (карта SEEN: каждая оценка сначала снимает свою прежнюю запись), — один пересчёт с начала (Deal.recounted), не больше.
//!   Кто вызывает: relay.rs (run_as), transfers.rs (unsent), credit_return_base.rs (once), return_depth.rs (seen).
//!   От чего зависит: relay.rs, relay_here.rs (place), return_ours.rs, closed_late.rs (counted), manual_halted.rs, sell_fact.rs (need), sell_loop.rs, ledger.rs, deal.rs, return_depth.rs (riders), unsettled.rs.
//!   Настройки: нет (базовое поведение). Память: карта — только на время перегона.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use crate::core::types::{Asset, VenueId};
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;
use super::relay_here::Place;
use super::sell_loop::Job;

/// Что известно о перегоне: повторный ли он, доказано ли, что вывод не запрашивался.
#[derive(Default)]
struct State {
    once: bool,
    unsent: bool,
}

static TRIPS: LazyLock<Mutex<HashMap<String, State>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Карта перегонов; отравленный замок — как есть. Ошибок нет.
fn map() -> MutexGuard<'static, HashMap<String, State>> {
    TRIPS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Один перегон автомата; Drop убирает запись (отмена, паника).
pub struct Trip(String);

impl Drop for Trip {
    fn drop(&mut self) {
        map().remove(&self.0);
    }
}

impl Trip {
    /// Что делает: перегон кончился. Возвращает: вывод доказанно не запрашивался. Ошибок нет.
    pub fn end(self) -> bool {
        let state = map().remove(&self.0);
        state.is_some_and(|s| s.unsent)
    }
}

/// Что делает: начинает перегон автомата. Принимает: ID сделки, повторный ли это выбор. Ошибок нет.
pub fn trip(deal: &str, once: bool) -> Trip {
    map().insert(deal.to_string(), State { once, unsent: false });
    Trip(deal.to_string())
}

/// Что делает: повторный ли перегон — счёт получателя читаем один раз, без ожидания. Принимает: ID сделки. Ошибок нет.
pub fn once(deal: &str) -> bool {
    map().get(deal).is_some_and(|s| s.once)
}

/// Что делает: отмечает, что вывод перегона доказанно не запрашивался; перегона автомата нет — ничего. Ошибок нет.
pub fn unsent(deal: &str) {
    if let Some(s) = map().get_mut(deal) {
        s.unsent = true;
    }
}

/// Что делает: можно ли выбрать выход ещё раз (шапка). Принимает: ядро, сделку задачи, откуда и куда ехали. Ошибок нет.
pub fn allowed(core: &Core, deal: &Deal, from: &VenueId, to: &VenueId) -> bool {
    !deal.reselected
        && lk(&core.inner.deals).get(&deal.id).is_some_and(|d| {
            d.step == Step::Transfer && d.transit_to.as_ref() == Some(to) && d.at == *from && d.qty == deal.qty
        })
}

/// Что делает: повторный выбор выхода (шапка). Принимает: ядро, сделку, куда ехали, причину срыва, продавать ли здесь при
/// итоге ≥ 0 (как у прерванного перегона). Ошибок нет: своих монет на месте нет или баланс не прочитан — сделка остановлена.
pub async fn run(core: &Core, mut deal: Deal, to: &VenueId, e: &OpError, profit_first: bool) {
    deal.reselected = true;
    deal.step = Step::Stuck;
    deal.transit_to = None;
    deal.relay_route = None;
    deal.fact_fresh = None;
    let why = format!(
        "Перегон на {} не отправлен — вывод не запрашивался: {e}",
        crate::notify::human::venue(&to.0)
    );
    deal.note(format!("{why}. Один раз выбираем выход заново по свежим ценам (решение 681)"));
    super::ledger::save(core, &deal).await;
    // На бирже факт счёта и долю сделки прочитает сам «Перегон» (sell_fact::before); у DEX и монеты газа — здесь.
    if !super::sell_fact::need(core, &deal) {
        let hand = Box::pin(super::return_ours::ours(core, &deal)).await;
        // Решение 670: монет меньше учёта — могла войти прежняя закрытая продажа: засчитать её, а не везти остаток. Попыток не было — без запросов.
        let whole = hand.as_ref().is_ok_and(|(q, _)| *q >= deal.qty);
        if !whole && super::closed_late::counted(core, &deal).await {
            return;
        }
        match super::relay_here::place(&why, hand) {
            Place::SellHere(q, note) => {
                let same = q == deal.qty && note.is_none();
                super::manual_halted::set_qty(&mut deal, q, note);
                if !same {
                    super::ledger::save(core, &deal).await;
                }
            }
            Place::Halt(text) => {
                return super::ledger::finish(core, &mut deal, Step::Halted, &text).await;
            }
        }
    }
    let text = format!("{}: {why} — один раз выбираем выход заново", deal.id);
    let deps = &core.inner.deps;
    deps.log(Level::Warn, "core.return_again", Some(&deal.at.0), text, None).await;
    super::sell_loop::hop(job(core, deal, profit_first)).await
}

/// «Перегон» с начала — продолжением цикла продажи (sell_loop.rs), без роста стека. Не-async: будущее собирается сразу в
/// куче, и рекурсия типов run_as → run → run_as разорвана (как в sell_next.rs). Ошибок нет.
#[inline(never)]
fn job(core: &Core, deal: Deal, profit_first: bool) -> Job {
    let c = core.clone();
    Box::pin(async move { super::relay::run_as(&c, deal, profit_first).await })
}

/// Ядро (у тестов их несколько в процессе), сделка, цель.
type Key = (usize, String, VenueId);

/// Кого видела последняя оценка цели; записи нет — соседей не было.
static SEEN: LazyLock<Mutex<HashMap<Key, Vec<String>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Карта SEEN; отравленный замок — как есть. Ошибок нет.
fn met() -> MutexGuard<'static, HashMap<Key, Vec<String>>> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

/// Номер ядра в карте. Ошибок нет.
fn of(core: &Core) -> usize {
    Arc::as_ptr(&core.inner) as usize
}

/// Записывает, кого видела оценка: прежняя запись снимается всегда, новая — только при соседях (шапка). Ошибок нет.
pub(super) fn seen(core: &Core, deal: &str, to: &VenueId, ids: Vec<String>) {
    let key = (of(core), deal.to_string(), to.clone());
    if ids.is_empty() {
        met().remove(&key);
        return;
    }
    let live = super::unsettled::ids(core);
    let mut m = met();
    m.retain(|k, _| k.0 != key.0 || live.contains(&k.1));
    m.insert(key, ids);
}

/// Что делает: сверка перед записью «перевод» — есть ли сосед, которого оценка цели не видела. Только память, без ожиданий.
/// Принимает: ядро, сделку, выбранную цель, монету на ней. Возвращает: ID новых соседей; None — их нет или пересчёт уже
/// был. Записи сделки о всех целях снимаются. Ошибок нет.
pub fn rival(core: &Core, deal: &Deal, to: &VenueId, a: &Asset) -> Option<String> {
    let mut known = Vec::new();
    met().retain(|k, ids| {
        let mine = k.0 == of(core) && k.1 == deal.id;
        if mine && k.2 == *to {
            known = std::mem::take(ids);
        }
        !mine
    });
    if deal.recounted {
        return None;
    }
    let mut new = super::return_depth::riders(core, &deal.id, to, a);
    new.retain(|r| !known.contains(&r.id));
    (!new.is_empty()).then(|| new.into_iter().map(|r| r.id).collect::<Vec<_>>().join(", "))
}

/// Что делает: один пересчёт «Перегона» с начала — продолжением цикла продажи. Принимает: ядро, сделку (шаг прежний, «перевод» не записан), цель, новых соседей, продавать ли здесь при итоге ≥ 0. Ошибок нет.
#[inline(never)]
pub fn recount(core: &Core, mut deal: Deal, to: &VenueId, who: &str, profit_first: bool) -> Job {
    let (core, to) = (core.clone(), to.clone());
    let why = format!(
        "Перегон на {}: пока считали, ту же площадку выбрали наши сделки {who} — считаем ещё раз (решение 682)",
        crate::notify::human::venue(&to.0)
    );
    deal.recounted = true;
    deal.fact_fresh = None;
    deal.note(why.clone());
    Box::pin(async move {
        super::ledger::save(&core, &deal).await;
        let text = format!("{}: {why}", deal.id);
        core.inner.deps.log(Level::Info, "core.relay", Some(&to.0), text, None).await;
        super::sell_loop::hop(job(&core, deal, profit_first)).await
    })
}
