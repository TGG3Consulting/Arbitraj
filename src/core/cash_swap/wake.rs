//! Файл: core/cash_swap/wake.rs
//! Что делает: решение 770, проект 6.7 — события, которые будят ждущий обмен, и память о том, что сделки держат на биржах. Обмен берёт отметку (ticket) ДО проверки, а
//! ждёт (until) после неё: событие, случившееся между ними, отметку уже изменило, и потерять его нельзя.
//! - money — денег валюты стало больше: пришли (credit_event.rs), новое чтение остатка больше прежнего (free_cash.rs) или их отпустила сделка (tracked);
//! - frame — кадр пары обмена; rates — новые K биржи (cash_rate_job.rs); pairs — справочник пар пересобран; secrets — сменились ключи;
//! - tracked — после каждой записи сделки: держит меньше, чем прежде, — деньги свободны и обмену, и покупке (пауза «ждёт пополнения» снимается). Прежней записи в
//!   учёте к этому моменту нет, поэтому прежние суммы помнятся здесь.
//!
//! Обменов нет — событие стоит одного чтения счётчика; списка валют нет ни у одной биржи — tracked сразу выходит.
//! Кто вызывает: tick.rs, rebuild.rs, engine.rs, credit_event.rs, free_cash.rs, ledger_now.rs; run.rs, send.rs, resolve.rs. От чего зависит: cash_return_hold.rs, unsettled.rs,
//! route_funds.rs. Настройки: через free_cash.rs — venue.quote_list, venue.quote_asset (только чтение).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use tokio::sync::Notify;

use crate::core::cash_return_hold::{Of, saved_returns};
use crate::core::cash_return_parts::{self as parts, Spot};
use crate::core::deal::Deal;
use crate::core::engine::{Core, lk};
use crate::core::types::{DexAccountId, VenueId};

/// Чего ждут.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Event {
    /// Валюты на бирже стало больше.
    Money(VenueId, String),
    /// Кадр пары обмена биржи.
    Frame(VenueId),
    /// K валют биржи.
    Rates(VenueId),
    Pairs,
    Secrets,
    /// Сменилась запись сделки этого кошелька DEX: он мог освободиться.
    Wallet(DexAccountId),
}

/// Биржа и валюта.
type Place = (VenueId, String);
/// Сколько держит сделка на одном месте.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Held {
    /// Как в резерве для покупок: вместе с ожидаемым от ордера обмена.
    all: Decimal,
    /// Что лежит на счёте: ожидаемое — ещё не деньги.
    lying: Decimal,
}

/// Сколько держит сделка по местам.
type Sums = HashMap<Place, Held>;

/// Остановка обмена без денег.
#[derive(Debug)]
struct Stopped {
    why: String,
    /// Когда спросили о прежнем ордере.
    at: Instant,
    /// Ответа нет или спросить было рано.
    owes: bool,
}

/// Спрашивать ли о прежнем ордере.
pub(super) enum Ask {
    Now,
    /// Рано: через столько.
    In(Duration),
    /// При такой остановке уже спросили.
    No,
}

/// Что сделка отпустила.
#[derive(Debug, Default, PartialEq)]
struct Freed {
    /// Резерв уменьшился: покупке свободного стало больше.
    reserve: Vec<Place>,
    /// Деньги на счёте больше не заняты: есть что менять другому обмену.
    money: Vec<Place>,
}

/// Обмены ядра (Inner.swaps).
pub struct Swaps {
    /// Когда запущен процесс: прежний процесс позже этого ничего не отправит.
    pub(super) born: DateTime<Utc>,
    running: AtomicUsize,
    counts: Mutex<HashMap<Event, u64>>,
    kick: Notify,
    held: Mutex<HashMap<String, Sums>>,
    /// Части, чей обмен уже ведёт задача.
    tasks: Mutex<HashSet<(String, Spot)>>,
    /// Сделки, чьи прежние ордера уже ищет задача (again.rs).
    seeks: Mutex<HashSet<String>>,
    /// Что бот ответил на «Обмена не было» и доказать не смог (hand.rs): по частям.
    told: Mutex<HashMap<(String, Spot), super::hand::Told>>,
    /// Остановки новых обменов без денег, при которых спрашивали о прежнем ордере (again.rs stopped): по частям.
    stops: Mutex<HashMap<(String, Spot), Stopped>>,
    /// Очередь обменов одной валюты на одной бирже: проверка денег и запись ордера — по одному.
    turns: Mutex<HashMap<Place, Arc<tokio::sync::Mutex<()>>>>,
}

impl Default for Swaps {
    fn default() -> Self {
        Self {
            born: Utc::now(),
            running: AtomicUsize::new(0),
            counts: Mutex::default(),
            kick: Notify::new(),
            held: Mutex::default(),
            tasks: Mutex::default(),
            seeks: Mutex::default(),
            told: Mutex::default(),
            stops: Mutex::default(),
            turns: Mutex::default(),
        }
    }
}

/// Отметка: сколько раз каждое событие уже было.
#[derive(Debug)]
pub(in crate::core) struct Ticket(Vec<(Event, u64)>);

/// Кто-то ждёт событий (Swaps::here).
pub(in crate::core) struct Here<'a>(&'a Swaps);

impl Drop for Here<'_> {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Swaps {
    /// Событие случилось. Обменов нет — ничего. Ошибок нет.
    fn happened(&self, e: Event) {
        if self.running.load(Ordering::SeqCst) == 0 {
            return;
        }
        *lk(&self.counts).entry(e).or_default() += 1;
        self.kick.notify_waiters();
    }

    /// Валюты на бирже стало больше или её отпустили. Ошибок нет.
    pub fn money(&self, venue: &VenueId, cur: &str) {
        self.happened(Event::Money(venue.clone(), cur.to_string()));
    }

    /// Остатки биржи прочитаны сверкой: ждущие её денег проверяют их. Обмен, начатый позже, остаток спросит сам. Ошибок нет.
    pub fn checked(&self, venue: &VenueId) {
        let all: Vec<String> = lk(&self.turns).keys().filter(|(v, _)| v == venue).map(|(_, cur)| cur.clone()).collect();
        for cur in all {
            self.money(venue, &cur);
        }
    }

    /// Записана сделка кошелька. Обменов нет — одно чтение счётчика. Ошибок нет.
    fn wallet(&self, acc: &DexAccountId) {
        if self.running.load(Ordering::SeqCst) != 0 {
            self.happened(Event::Wallet(acc.clone()));
        }
    }

    /// У биржи новые K или стало ясно, что без человека их не будет (cash_rate_job.rs). Ошибок нет.
    pub fn rates(&self, venue: &VenueId) {
        self.happened(Event::Rates(venue.clone()));
    }

    /// Кадр пары, похожей на пару обмена. Ошибок нет.
    pub fn frame(&self, venue: &VenueId) {
        self.happened(Event::Frame(venue.clone()));
    }

    /// Справочник пар пересобран. Ошибок нет.
    pub fn pairs(&self) {
        self.happened(Event::Pairs);
    }

    /// Сменились секреты. Ошибок нет.
    pub fn secrets(&self) {
        self.happened(Event::Secrets);
    }

    /// Отметка событий — брать до проверки. Ошибок нет.
    pub(in crate::core) fn ticket(&self, on: &[Event]) -> Ticket {
        let counts = lk(&self.counts);
        Ticket(on.iter().map(|e| (e.clone(), counts.get(e).copied().unwrap_or_default())).collect())
    }

    /// Было ли одно из событий `on` после отметки. Ошибок нет.
    pub(in crate::core) fn passed(&self, ticket: &Ticket, on: &[Event]) -> bool {
        let counts = lk(&self.counts);
        ticket.0.iter().any(|(e, n)| on.contains(e) && counts.get(e).copied().unwrap_or_default() > *n)
    }

    /// Ждёт любого из событий `on` после отметки, не дольше `pause` (None — только событие). Событие уже было — сразу. Ошибок нет.
    pub(in crate::core) async fn until(&self, ticket: &Ticket, on: &[Event], pause: Option<Duration>) {
        let grew = || self.passed(ticket, on);
        let events = async {
            loop {
                let kick = self.kick.notified();
                tokio::pin!(kick);
                // Записаться — до сверки: событие после неё уже разбудит.
                kick.as_mut().enable();
                if grew() {
                    return;
                }
                kick.await;
            }
        };
        match pause {
            Some(pause) => tokio::select! { () = events => {}, () = tokio::time::sleep(pause) => {} },
            None => events.await,
        }
    }

    /// Ждущий, у которого обмена нет: до конца ожидания события считаются. Ошибок нет.
    pub(in crate::core) fn here(&self) -> Here<'_> {
        self.running.fetch_add(1, Ordering::SeqCst);
        Here(self)
    }

    /// Берёт часть себе; false — её обмен уже ведут. Ошибок нет.
    pub(super) fn take(&self, deal: &str, spot: &Spot) -> bool {
        let new = lk(&self.tasks).insert((deal.to_string(), spot.clone()));
        if new {
            self.running.fetch_add(1, Ordering::SeqCst);
        }
        new
    }

    /// Обмен больше не ведётся. Ошибок нет.
    pub(super) fn free(&self, deal: &str, spot: &Spot) {
        if lk(&self.tasks).remove(&(deal.to_string(), spot.clone())) {
            self.running.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Берёт поиск прежних ордеров сделки себе; false — их уже ищут. Ошибок нет.
    pub(super) fn seek(&self, deal: &str) -> bool {
        lk(&self.seeks).insert(deal.to_string())
    }

    /// Поиск кончился. Ошибок нет.
    pub(super) fn sought(&self, deal: &str) {
        lk(&self.seeks).remove(deal);
    }

    /// Обмен части встал без денег с причиной `why`: спрашивать ли о прежнем ордере сейчас. `every` — не чаще. Ошибок нет.
    pub(super) fn stop(&self, place: &(String, Spot), why: &str, every: Option<Duration>) -> Ask {
        let mut all = lk(&self.stops);
        if let Some(x) = all.get_mut(place) {
            if x.why == why && !x.owes {
                return Ask::No;
            }
            if let Some(rest) = every.and_then(|every| every.checked_sub(x.at.elapsed())).filter(|rest| !rest.is_zero()) {
                x.owes = true;
                return Ask::In(rest);
            }
        }
        all.insert(place.clone(), Stopped { why: why.to_string(), at: Instant::now(), owes: false });
        Ask::Now
    }

    /// На этот вопрос не ответили. Ошибок нет.
    pub(super) fn unanswered(&self, place: &(String, Spot)) {
        if let Some(x) = lk(&self.stops).get_mut(place) {
            x.owes = true;
        }
    }

    /// Что ответили о части. Ошибок нет.
    pub(super) fn told(&self, place: &(String, Spot)) -> Option<super::hand::Told> {
        lk(&self.told).get(place).cloned()
    }

    pub(super) fn tell(&self, place: (String, Spot), x: super::hand::Told) {
        lk(&self.told).insert(place, x);
    }

    pub(super) fn forget(&self, place: &(String, Spot)) {
        lk(&self.told).remove(place);
        lk(&self.stops).remove(place);
    }

    /// Очередь валюты на бирже. Ошибок нет.
    pub(super) fn turn(&self, venue: &VenueId, cur: &str) -> Arc<tokio::sync::Mutex<()>> {
        lk(&self.turns).entry((venue.clone(), cur.to_string())).or_default().clone()
    }

    /// Запоминает, что держит сделка. Возвращает: где стала держать меньше. Ошибок нет.
    fn swap_held(&self, deal: &str, now: Sums) -> Freed {
        let mut held = lk(&self.held);
        let mut freed = Freed::default();
        for (place, was) in held.remove(deal).unwrap_or_default() {
            let now = now.get(&place).copied().unwrap_or_default();
            if now.lying < was.lying {
                freed.money.push(place.clone());
            }
            if now.all < was.all {
                freed.reserve.push(place);
            }
        }
        if !now.is_empty() {
            held.insert(deal.to_string(), now);
        }
        freed
    }
}

/// Сколько сделка держит в возврате, по биржам и валютам, — тем же счётом, что резерв (cash_return_hold.rs). Ошибок нет.
fn sums(core: &Core, d: &Deal) -> Sums {
    if !crate::core::unsettled::keep(d) {
        return Sums::new();
    }
    let main = |v: &VenueId| crate::core::quote_unit::of(core, v);
    let place = |v: &VenueId, cur: Option<&str>| (v.clone(), cur.map_or_else(|| main(v), str::to_string));
    let mut places: HashSet<Place> = parts::all(d).iter().flat_map(|p| p.holding()).map(|m| place(m.at, m.cur)).collect();
    if let Some(g) = &d.group
        && let Some((from, _)) = &g.wait
    {
        places.insert(place(from, g.cur.as_deref()));
    }
    if d.cash.as_ref().is_some_and(|c| c.closing.is_some()) {
        places.extend(d.cash_parts.iter().map(|p| (p.venue.clone(), p.quote.clone())));
    }
    let coming = |v: &VenueId, cur: &str| -> Decimal {
        let all = parts::all(d).into_iter().flat_map(|p| p.holding());
        all.filter(|m| m.at == v && m.cur == Some(cur)).map(|m| m.coming).sum()
    };
    let sum = |(v, cur): Place| {
        let all = saved_returns(d, &v, Of { cur: &cur, main: &main(&v) }).ok()?;
        let lying = all - coming(&v, &cur);
        (all > Decimal::ZERO).then_some(((v, cur), Held { all, lying }))
    };
    places.into_iter().filter_map(sum).collect()
}

/// Сделка записана: держит меньше — деньги свободны. Зовётся вне замка учёта. Ошибок нет.
pub(in crate::core) fn tracked(core: &Core, d: &Deal) {
    let swaps = &core.inner.swaps;
    if !core.inner.cash_rates.any() && lk(&swaps.held).is_empty() {
        return;
    }
    if let Some(acc) = &d.dex_account {
        swaps.wallet(acc);
    }
    core.inner.cash_twins.moved();
    let freed = swaps.swap_held(&d.id, sums(core, d));
    for (venue, cur) in &freed.reserve {
        crate::core::free_cash::released(core, venue, cur);
    }
    // Ордер обмена отклонён — ожидаемого не будет: покупке это «свободно больше», а другому обмену денег не прибавилось.
    for (venue, cur) in &freed.money {
        swaps.money(venue, cur);
    }
}

/// После перезапуска: что держат незаконченные сделки. Списка валют нет ни у одной биржи — только сделки со снимком валют: списки могли снять, а их части ждут событий
/// (tracked без этой памяти выходит сразу). Таких нет — ничего. Ошибок нет.
pub(super) fn remember(core: &Core) {
    let listed = crate::core::cash_rate::listed(core).is_some();
    let ids = crate::core::unsettled::ids(core);
    let deals: Vec<Deal> = {
        let all = lk(&core.inner.deals);
        ids.iter().filter_map(|id| all.get(id)).filter(|d| listed || d.cash.is_some()).cloned().collect()
    };
    for d in &deals {
        core.inner.swaps.swap_held(&d.id, sums(core, d));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> VenueId {
        VenueId("gate".into())
    }

    /// Событие между проверкой и ожиданием не теряется; чужая валюта и чужая биржа не будят.
    #[tokio::test(start_paused = true)]
    async fn event_between_check_and_wait_is_kept() {
        let s = Swaps::default();
        let on = [Event::Money(gate(), "USDC".into()), Event::Secrets];
        let hour = Duration::from_secs(3600);
        assert!(s.take("д", &Spot::from(&gate())) && !s.take("д", &Spot::from(&gate())));
        let ticket = s.ticket(&on);
        s.money(&gate(), "USDC");
        tokio::time::timeout(Duration::from_millis(1), s.until(&ticket, &on, None)).await.expect("событие было до ожидания");
        let ticket = s.ticket(&on);
        s.money(&gate(), "USDT");
        s.money(&VenueId("mexc".into()), "USDC");
        s.frame(&gate());
        assert!(tokio::time::timeout(hour, s.until(&ticket, &on, None)).await.is_err(), "не его события");
        let started = tokio::time::Instant::now();
        s.until(&ticket, &on, Some(Duration::from_secs(5))).await;
        assert_eq!(started.elapsed(), Duration::from_secs(5), "пауза");
        // Пришло во время ожидания.
        let (a, ()) = tokio::join!(tokio::time::timeout(hour, s.until(&ticket, &on, None)), async { s.secrets() });
        a.expect("разбужен");
        s.free("д", &Spot::from(&gate()));
        assert!(s.take("д", &Spot::from(&gate())));
    }

    /// Сделка держит меньше — место названо; столько же и больше — нет; ушла из учёта — отпущено всё.
    #[test]
    fn less_is_released() {
        let s = Swaps::default();
        let (c, t) = ((gate(), "USDC".to_string()), (gate(), "USDT".to_string()));
        let held = |all: i64, coming: i64| Held { all: all.into(), lying: (all - coming).into() };
        let sums = |a: i64, b: Held| Sums::from([(c.clone(), held(a, 0)), (t.clone(), b)]);
        assert_eq!(s.swap_held("д", sums(100, held(50, 0))), Freed::default());
        assert_eq!(s.swap_held("д", sums(100, held(160, 100))), Freed::default());
        // Ожидаемого не будет: резерв меньше, а денег на счёте не прибавилось.
        assert_eq!(s.swap_held("д", sums(100, held(60, 0))), Freed { reserve: vec![t.clone()], money: vec![] });
        assert_eq!(s.swap_held("д", sums(40, held(70, 0))), Freed { reserve: vec![c.clone()], money: vec![c.clone()] });
        let last = s.swap_held("д", Sums::new());
        assert_eq!((last.reserve.len(), last.money.len()), (2, 2));
        assert!(lk(&s.held).is_empty());
    }
}
