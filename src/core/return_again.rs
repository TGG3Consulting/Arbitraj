//! Файл: core/return_again.rs
//! Что делает: решение 681 — «Перегон» автомата не состоялся, а вывод доказанно не запрашивался (ожидание чистого счёта вышло,
//! нет адреса, сети, маршрута): один раз выбираем выход заново по свежим ценам, а не продаём сразу здесь без сравнения.
//! - trip / once / unsent / Trip::end — связь relay.rs с переводом на время одного перегона: повторный ли он (тогда чтение
//!   счёта получателя одно, credit_return_base.rs) и дошёл ли перевод до запроса вывода (return_prep.rs not_sent). Записи
//!   нет у первого вывода сделки и у кнопки «Продать и перегнать»: их поведение прежнее.
//! - allowed: повтор один до состоявшегося перегона (Deal.reselected), и сделка в учёте всё ещё наша.
//! - run: сделка сохраняется застрявшей ДО любых запросов — с этого мига соседи не видят её в пути; дальше обычный «Перегон»
//!   с начала (цены, цели, запас, пороги убытка, пределы перегонов — relay.rs run_as).
//!
//! Неизвестный исход и отказ площадки сюда не попадают: первый — остановка, второй — продажа здесь по порогу, как раньше.
//! Кто вызывает: relay.rs (run_as), transfers.rs (unsent), credit_return_base.rs (once).
//! От чего зависит: relay.rs, relay_here.rs (place), closed_late.rs (counted), remain_read.rs, remain_others.rs, manual_halted.rs, sell_fact.rs (need), sell_loop.rs, ledger.rs, deal.rs.
//! Настройки: нет (базовое поведение). Память: карта — только на время перегона.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::op_error::OpError;
use super::relay_here::Place;
use super::remain_others::{Own, own_qty};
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
        let hand = Box::pin(ours(core, &deal)).await;
        // Решение 670: монет меньше учёта — могла войти прежняя закрытая продажа: засчитать её, а не остановить сделку и не везти
        // остаток. Попыток не было — без запросов.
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

/// Что делает: сколько монет сделки на месте. Чужие на том же кошельке — других сделок и взятые человеком — вычитаются (remain_others.rs
/// own_qty): иначе они скрыли бы недостачу, и перегон увёз бы их. Чтение баланса одно; продажа другой сделки с этого счёта сначала
/// кончается (credit_lock.rs). У монеты газа — on_hand: там резерв на газ. Принимает: ядро, сделку. Возвращает: количество не больше
/// учёта и заметку о чужих. Ошибки: пусто, всё чужое, баланс не прочитан.
async fn ours(core: &Core, deal: &Deal) -> Result<(Decimal, Option<String>), String> {
    let (at, a) = (&deal.at, deal.held_asset());
    if super::native::is_native(core, a) {
        return super::manual_halted::on_hand(core, deal, at, a, deal.qty).await;
    }
    let (fact, others) = super::remain_read::read(core, deal).await;
    let fact = fact?;
    let foreign = || format!("из {fact} {} на {} чужие {}: {}", a.ticker, at.0, others.qty, others.words.join("; "));
    match own_qty(deal.qty, fact, &others) {
        Own::Qty(q) if q > Decimal::ZERO => Ok((q, (q < deal.qty && others.qty > Decimal::ZERO).then(foreign))),
        Own::Qty(_) => Err(format!("на {} нет свободных {} — если продали сами, нажмите «Продано вручную»", at.0, a.ticker)),
        Own::Human => Err(format!("своих нет, {}", foreign())),
    }
}

/// «Перегон» с начала — продолжением цикла продажи (sell_loop.rs), без роста стека. Не-async: будущее собирается сразу в
/// куче, и рекурсия типов run_as → run → run_as разорвана (как в sell_next.rs). Ошибок нет.
#[inline(never)]
fn job(core: &Core, deal: Deal, profit_first: bool) -> Job {
    let c = core.clone();
    Box::pin(async move { super::relay::run_as(&c, deal, profit_first).await })
}
