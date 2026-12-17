//! Файл: venues/bsc_dex/node/queue.rs
//! Что делает: очередь мест к узлу BSC со срочностью (решение 61). Место — время `step` (темп считает node/pace.rs).
//! Освободившееся место получает первый ждущий старшего класса (gateway/urgency.rs: Trade → Check → Quote →
//! Background), внутри класса — по приходу; строгий порядок подтверждён Тиграном. Чтобы фон (загрузка пулов, цикл
//! квотера) не голодал, у него гарантированная доля мест — настройка bsc.node_background_share_pct (передаётся сюда
//! числом p): пока фон ждёт, каждое место, отданное не фону, добавляет фону p / (100 − p) «права»; набралось целое —
//! следующее место идёт фону. Так при постоянном ожидании фон получает p % мест. Нет доли (не задана, 0) — строгий
//! порядок. Отменённый запрос (drop) уходит из очереди. Пауза всей очереди (429) — hold.
//! Задача settle-base-verify: класс Verify (цикл сверки с квотером, ниже фона) — своя гарантированная доля тем же
//! правилом (bsc.node_verify_share_pct, Shares::verify): пока Verify ждёт, каждое место, отданное не ему, добавляет ему
//! v / (100 − v) права. Права фона и сверки копятся независимо; набралось у обоих — первым фон. Доля сверки 0 —
//! Verify получает место, только когда никто старше не ждёт.
//! Решение 501 (Р22, меняет решение 61): задана bsc.node_starve_guard_ms (Shares.grace) — пока ждёт Trade, места по
//! долям не отдаются; предохранитель от голодания: первый ждущий ниже Trade, ждущий не меньше grace, получает следующее
//! место; права долей копятся только за места не Trade. Аудит С3: предохранитель отдаёт ниже Trade при ждущем Trade
//! не больше одного места за grace (last_starve), иначе забитая очередь фона забирала бы каждое место. Не задана — всё
//! как выше.
//! Инцидент 06.12.2026 (живой бот, 11:11–11:41 UTC, bsc_dex = 200 мс): предохранитель брал первого голодного по порядку
//! КЛАССА (BTreeSet (класс, номер)), а место ниже Trade при ждущем Trade — одно за grace на всех. Чтения каждого блока
//! (Check) голодали всегда — фон и сверка не получали мест никогда. Теперь место предохранителя получает самый долго
//! ждущий ниже Trade (меньший номер прихода — раньше пришёл): ни один класс не голодает бесконечно. Доли и grace —
//! из последнего вызова take_shares (State::shares), а не снимок при входе: снятая или изменённая на лету настройка
//! сразу действует и на уже ждущих (смена — будит всех), все ждущие видят одно правило.
//! Решение 503 (динамическая очередь узла, Тигран 06.12.2026): take_calls — место считается в вызовах, его время
//! (вызовов / темп) берётся из ДЕЙСТВУЮЩЕГО темпа в момент выдачи и в момент проверки «когда свободно» (State.prev),
//! поэтому смена темпа (настройка или динамика node/pace_adapt.rs) сразу действует и на ждущих. Задано окно спроса
//! (Dynamic.window) — выбор следующего ждущего по спросу (node/queue_demand.rs) вместо прав долей; предохранитель
//! bsc.node_starve_guard_ms — поверх. Учёт для сводки в журнал — node/queue_report.rs.
//! Без классов (reserve) — очередь индексатора (directory/limit.rs).
//! Кто вызывает: node/pace.rs (take_calls, замеры, report_due), node/service_pace.rs (woken — решение 570), directory/limit.rs (reserve, hold),
//! tests/bsc_dex_node_priority.rs, tests/bsc_dex_node_starve.rs, tests/bsc_dex_node_dynamic.rs.
//! От чего зависит: gateway/urgency.rs, node/queue_demand.rs, node/pace_adapt.rs, node/queue_report.rs, tokio.
//! Настройки: нет своих (доли, темп, окно приходят от pace.rs).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use super::pace_adapt::{Adapt, Rate};
use super::queue_demand::Window;
use super::queue_report::Counters;
use crate::gateway::urgency::Urgency;

/// Решение 503: настройки динамической очереди на момент входа (node/pace.rs читает их при каждом запросе).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Dynamic {
    /// bsc.node_http_rps — темп (стартовый при динамике), вызовов/с.
    pub base_rps: f64,
    /// Динамический темп (node/pace_adapt.rs); None — темп ровно base_rps.
    pub adapt: Option<Adapt>,
    /// bsc.node_demand_window_ms — окно спроса; None — выбор по правам долей, как раньше.
    pub window: Option<Duration>,
}

/// Время места: фиксированное (take, take_shares) или вызовов по действующему темпу (take_calls).
#[derive(Clone, Copy)]
enum Cost {
    Fixed(Duration),
    Calls(f64),
}

/// Общая очередь запросов к узлу HTTP. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Pace {
    state: Arc<Mutex<State>>,
    /// Будит ждущих: место отдано, ждущий ушёл, пауза очереди изменилась.
    wake: Arc<Notify>,
}

#[derive(Default)]
struct State {
    /// Когда может уйти следующий запрос. None — сразу.
    next: Option<Instant>,
    /// Ждущие места: (класс, номер прихода). Первый — следующий на отправку (если не очередь доли фона).
    waiting: BTreeSet<(Urgency, u64)>,
    /// Номер следующего пришедшего.
    seq: u64,
    /// Накопленное право фона на место (доля фона).
    credit: f64,
    /// Накопленное право сверки (класс Verify) на место (доля сверки, settle-base-verify).
    credit_v: f64,
    /// Решение 501: время прихода ждущего (по номеру) — для предохранителя от голодания.
    arrived: HashMap<u64, Instant>,
    /// Аудит С3: когда предохранитель последний раз отдал место ниже Trade при ждущем Trade — не чаще одного за grace.
    last_starve: Option<Instant>,
    /// Инцидент 06.12: действующие доли и grace — из последнего take_shares (общие для всех ждущих).
    shares: Shares,
    /// Решение 503: окно спроса по классам.
    win: Window,
    /// Решение 503: действующий темп и здоровье узла.
    rate: Rate,
    /// Решение 503: последняя выдача по вызовам (когда, вызовов) — свободно в when + вызовов / темп.
    prev: Option<(Instant, f64)>,
    /// Решение 503: счётчики сводки в журнал.
    report: Counters,
}

/// Гарантированные доли мест, %: фона (bsc.node_background_share_pct) и сверки с квотером
/// (bsc.node_verify_share_pct). 0 — доли нет.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Shares {
    pub background: f64,
    pub verify: f64,
    /// Решение 501 (Р22): bsc.node_starve_guard_ms — Some: строгий приоритет Trade (доли при ждущем Trade не
    /// отдаются) и предохранитель: первый ждущий ниже Trade, ждущий не меньше этого, получает следующее место.
    /// None (не задана, 0) — как раньше (решение 61).
    pub grace: Option<Duration>,
}

/// Прибавка права за одно место, отданное другому, при доле `share` %. Ошибок нет.
fn gain(share: f64) -> f64 {
    if share >= 100.0 {
        1.0
    } else {
        share / (100.0 - share)
    }
}

impl State {
    /// Первый ждущий класса. Ошибок нет.
    fn first_of(&self, class: Urgency) -> Option<(Urgency, u64)> {
        self.waiting.iter().find(|(c, _)| *c == class).copied()
    }

    /// Кто получит следующее место: фон, если его право набралось и он ждёт; затем сверка (Verify) так же; иначе первый
    /// по порядку.
    fn chosen(&self, now: Instant) -> Option<(Urgency, u64)> {
        let guard = self.guarded(now);
        if guard.is_some() {
            return guard;
        }
        if self.win.span.is_some() {
            // Решение 503: делёж по спросу (node/queue_demand.rs).
            return self.win.pick(&self.waiting, &self.shares);
        }
        self.by_credit()
    }

    /// Решение 503: когда свободно следующее место: позже из паузы/фиксированного места и последней выдачи по
    /// вызовам при ДЕЙСТВУЮЩЕМ темпе. None — сразу. Ошибок нет.
    fn free_at(&self) -> Option<Instant> {
        let by_calls = self
            .prev
            .filter(|_| self.rate.cur > 0.0)
            .map(|(t, w)| t + Duration::from_secs_f64(w / self.rate.cur));
        match (self.next, by_calls) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// Предохранитель решения 501: самый долго ждущий ниже Trade, ждущий не меньше grace. Ошибок нет.
    fn guarded(&self, now: Instant) -> Option<(Urgency, u64)> {
        let grace = self.shares.grace;
        if let Some(g) = grace
            && self
                .last_starve
                .is_none_or(|t| now.saturating_duration_since(t) >= g)
        {
            // Решение 501, инцидент 06.12: место предохранителя — самому долго ждущему ниже Trade (меньший номер —
            // раньше пришёл), если он ждёт не меньше grace. Не по порядку класса: иначе постоянно голодный Check
            // забирал каждое такое место, и фон со сверкой не получали ничего.
            let starved = self
                .waiting
                .iter()
                .filter(|(c, _)| *c != Urgency::Trade)
                .min_by_key(|(_, n)| *n)
                .filter(|(_, n)| {
                    self.arrived
                        .get(n)
                        .is_some_and(|t| now.saturating_duration_since(*t) >= g)
                });
            if let Some(k) = starved {
                return Some(*k);
            }
        }
        None
    }

    /// Выбор по правам долей (решения 61, 501). Ошибок нет.
    fn by_credit(&self) -> Option<(Urgency, u64)> {
        let grace = self.shares.grace;
        if grace.is_some() {
            // Ждёт Trade — место ему, доли не применяются.
            if let Some(k) = self.first_of(Urgency::Trade) {
                return Some(k);
            }
        }
        if self.credit >= 1.0
            && let Some(k) = self.first_of(Urgency::Background)
        {
            return Some(k);
        }
        if self.credit_v >= 1.0
            && let Some(k) = self.first_of(Urgency::Verify)
        {
            return Some(k);
        }
        self.waiting.first().copied()
    }

    /// Учёт отданного места для долей фона и сверки. Принимает: кому отдано, доли (%). Ошибок нет.
    fn account(&mut self, given: Urgency) {
        let share = self.shares;
        // Решение 501: при строгом приоритете Trade права копятся только за места, отданные не Trade (иначе после пачки
        // мест сделки фон получил бы серию мест подряд).
        if share.grace.is_some() && given == Urgency::Trade {
            return;
        }
        let waits = |c: Urgency| self.waiting.iter().any(|(k, _)| *k == c);
        let (bg, vf) = (waits(Urgency::Background), waits(Urgency::Verify));
        if given == Urgency::Background {
            self.credit = (self.credit - 1.0).max(0.0);
        } else if share.background > 0.0 && bg {
            self.credit += gain(share.background);
        }
        if given == Urgency::Verify {
            self.credit_v = (self.credit_v - 1.0).max(0.0);
        } else if share.verify > 0.0 && vf {
            self.credit_v += gain(share.verify);
        }
    }
}

/// Место ждущего в очереди; уходит из очереди при отмене запроса (drop) — чтобы не задерживать других.
struct Ticket<'a> {
    pace: &'a Pace,
    key: (Urgency, u64),
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let mut st = self.pace.lock();
        st.arrived.remove(&self.key.1);
        let removed = st.waiting.remove(&self.key);
        drop(st);
        if removed {
            self.pace.wake.notify_waiters();
        }
    }
}

impl Pace {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Решение 570 (этап 2): пробуждение рыночной очереди (место отдано, ждущий ушёл, пауза) — только чтение для
    /// привратника очереди служб вселенной (node/service_pace.rs gatekeeper); выдача мест не меняется. Ошибок нет.
    pub(crate) fn woken(&self) -> tokio::sync::futures::Notified<'_> {
        self.wake.notified()
    }

    /// Занимает место в очереди на время `step` без классов (одна очередь индексатора, directory/limit.rs).
    /// Возвращает: когда отправлять. Ошибок нет.
    pub(crate) fn reserve(&self, step: Duration) -> Instant {
        let mut st = self.lock();
        let now = Instant::now();
        let slot = st.next.map_or(now, |n| n.max(now));
        st.next = Some(slot + step);
        slot
    }

    /// Вся очередь ждёт не меньше `pause` от текущего момента. Ошибок нет.
    pub(crate) fn hold(&self, pause: Duration) {
        let mut st = self.lock();
        let until = Instant::now() + pause;
        st.next = Some(st.next.map_or(until, |n| n.max(until)));
        drop(st);
        self.wake.notify_waiters();
    }

    /// Ждёт своего места с классом `class` и занимает его на `step` (см. шапку). Принимает: класс, время места,
    /// долю фона в процентах (0 — строгий порядок). Ошибок нет.
    pub async fn take(&self, class: Urgency, step: Duration, share: f64) {
        let shares = Shares {
            background: share,
            verify: 0.0,
            grace: None,
        };
        self.take_shares(class, step, shares).await;
    }

    /// То же, что take, с долями фона и сверки (Shares; settle-base-verify). Принимает: класс, время места, доли.
    /// Ошибок нет.
    pub async fn take_shares(&self, class: Urgency, step: Duration, share: Shares) {
        self.take_inner(class, Cost::Fixed(step), share, None).await;
    }

    /// Решение 503: ждёт места на `weight` вызовов с классом `class`; время места — вызовов / действующий темп.
    /// Принимает: класс, вызовов, доли, настройки динамики (Dynamic). Ошибок нет.
    pub async fn take_calls(&self, class: Urgency, weight: usize, share: Shares, dynm: Dynamic) {
        self.take_inner(class, Cost::Calls(weight.max(1) as f64), share, Some(dynm)).await;
    }

    /// Замер времени ответа узла на один запрос (динамический темп). Ошибок нет.
    pub fn note_latency(&self, d: Duration) {
        self.lock().rate.latency(d);
    }

    /// Замер возраста головы, мс (динамический темп). Ошибок нет.
    pub fn note_head_age(&self, ms: i64) {
        self.lock().rate.head_age(ms);
    }

    /// Узел ответил «превышен лимит» (динамический темп). Ошибок нет.
    pub fn note_limited(&self) {
        self.lock().rate.limited();
    }

    /// Действующий темп, вызовов/с (0 — ещё не задан). Ошибок нет.
    pub fn rate(&self) -> f64 {
        self.lock().rate.cur
    }

    /// Сводка за истёкший период `every` (node/queue_report.rs). Возвращает: (текст, данные) или None. Ошибок нет.
    pub fn report_due(&self, every: Duration) -> Option<(String, serde_json::Value)> {
        let mut st = self.lock();
        let st = &mut *st;
        st.report.due(every, Instant::now(), &st.rate)
    }

    /// Общий путь take_shares и take_calls. Ошибок нет.
    async fn take_inner(&self, class: Urgency, cost: Cost, share: Shares, dynm: Option<Dynamic>) {
        let w = match cost {
            Cost::Calls(w) => w,
            Cost::Fixed(_) => 1.0,
        };
        let ticket = {
            let mut st = self.lock();
            let now = Instant::now();
            st.seq += 1;
            let key = (class, st.seq);
            st.waiting.insert(key);
            st.arrived.insert(key.1, now);
            // Инцидент 06.12: настройка изменилась (снята, задана, другое число) — новое правило всем ждущим сразу.
            let mut changed = st.shares != share;
            st.shares = share;
            if let Some(d) = dynm {
                // Решение 503: темп, его динамика и окно — тоже всем ждущим сразу.
                changed |= st.rate.configure(d.base_rps, d.adapt, now);
                changed |= st.rate.tick(now);
                changed |= st.win.span != d.window;
                st.win.set_span(d.window, now);
            }
            st.win.note(false, class, w, now);
            st.report.arrive(class, w);
            drop(st);
            if changed {
                self.wake.notify_waiters();
            }
            Ticket { pace: self, key }
        };
        loop {
            // Подписка до проверки: пробуждение между проверкой и ожиданием не теряется (Notify::notified).
            let woke = self.wake.notified();
            let wait_until = {
                let mut st = self.lock();
                let now = Instant::now();
                let grace = st.shares.grace;
                if st.chosen(now) != Some(ticket.key) {
                    // Решение 501: ждущий ниже Trade перепроверяет себя, когда станет голодным (будят и выдачи мест).
                    grace
                        .filter(|_| class != Urgency::Trade)
                        .and_then(|g| {
                            // Голоден с arrived + g, но место ему — не раньше last_starve + g (аудит С3).
                            let mine = st.arrived.get(&ticket.key.1).map(|t| *t + g)?;
                            Some(st.last_starve.map_or(mine, |l| mine.max(l + g)))
                        })
                        .filter(|t| *t > now)
                } else if st.free_at().is_none_or(|n| n <= now) {
                    st.waiting.remove(&ticket.key);
                    let came = st.arrived.remove(&ticket.key.1).unwrap_or(now);
                    st.report.grant(class, w, now.saturating_duration_since(came));
                    st.win.note(true, class, w, now);
                    if !st.waiting.is_empty() {
                        // Решение 503: после выдачи ещё ждут — спрос выше темпа (повод поднять темп).
                        st.rate.backlog();
                    }
                    // Аудит С3: место ниже Trade при ждущем Trade — это место предохранителя; следующее — через grace.
                    if grace.is_some()
                        && class != Urgency::Trade
                        && st.first_of(Urgency::Trade).is_some()
                    {
                        st.last_starve = Some(now);
                    }
                    st.account(class);
                    match cost {
                        Cost::Fixed(step) => {
                            st.next = Some(now + step);
                            st.prev = None;
                        }
                        Cost::Calls(w) => st.prev = Some((now, w)),
                    }
                    drop(st);
                    self.wake.notify_waiters();
                    return;
                } else {
                    st.free_at()
                }
            };
            match wait_until {
                Some(at) => {
                    tokio::select! {
                        _ = tokio::time::sleep_until(at) => {}
                        _ = woke => {}
                    }
                }
                None => woke.await,
            }
        }
    }
}
