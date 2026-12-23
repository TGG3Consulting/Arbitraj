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
//! Решение 582 (часть A): выбор вынесен в node/queue_pick.rs (O(log N) вместо перебора всех ждущих). Ждущие не будятся
//! стадом: у каждого свой колокол (node/queue_bell.rs), после каждой мутации (приход, выдача, уход, hold) и после
//! каждого пробуждения невыбранного звонят только выбранному, если звонили не ему (State.bells.rung). Выбранный спит
//! до min(свободно, ближайшая смена выбора по времени — Line::next_change), невыбранный — до колокола (таймер
//! голодания — только у старейшего ниже Trade). Смена долей, темпа или окна — звонок всем (редко). Pace.wake
//! (notify_waiters) остаётся на выдаче, уходе, hold и смене — его слушает только привратник служб (service_pace.rs).
//! Порядок выдачи не меняется. Место по вызовам начинается в плановый момент «свободно» (не раньше «сейчас − 1 мс» —
//! разрешение таймера tokio): при w / R < 1 мс выдача не упирается в ~1000 мест/с (Н2 критики реализации 582).
//! Без классов (reserve) — очередь индексатора (directory/limit.rs).
//! Кто вызывает: node/pace.rs (take_calls, замеры, report_due), node/service_pace.rs (woken — решение 570), directory/limit.rs (reserve, hold),
//! node/board_reg.rs (snapshot, kick — сторож расчётов 582), tests/bsc_dex_node_priority.rs, tests/bsc_dex_node_starve.rs,
//! tests/bsc_dex_node_dynamic.rs, tests/bsc_dex_queue_live_582.rs.
//! От чего зависит: gateway/urgency.rs, gateway/wait_board.rs (QueueSnap), node/queue_pick.rs, node/queue_bell.rs,
//! node/queue_demand.rs, node/pace_adapt.rs, node/queue_report.rs, tokio.
//! Настройки: нет своих (доли, темп, окно приходят от pace.rs).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use super::pace_adapt::{Adapt, Rate};
use super::queue_bell::Bells;
use super::queue_pick::{Key, Line};
use super::queue_report::Counters;
use crate::gateway::urgency::Urgency;
use crate::gateway::wait_board::QueueSnap;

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

/// Разрешение таймера tokio: «Sleep operates at millisecond granularity» (docs.rs tokio::time::sleep) — выбранный
/// ждущий просыпается не раньше следующей миллисекунды; столько же — наибольший всплеск мест (Н2 критики реализации 582).
const TIMER_RES: Duration = Duration::from_millis(1);

/// Время места: фиксированное (take, take_shares) или вызовов по действующему темпу (take_calls).
#[derive(Clone, Copy)]
enum Cost {
    Fixed(Duration),
    Calls(f64),
}

/// Общая очередь запросов к узлу HTTP. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Pace {
    pub(super) state: Arc<Mutex<State>>,
    /// Пробуждение привратника служб (решение 570): место отдано, ждущий ушёл, пауза или правило изменились.
    pub(super) wake: Arc<Notify>,
}

#[derive(Default)]
pub(super) struct State {
    /// Когда может уйти следующий запрос. None — сразу.
    next: Option<Instant>,
    /// Номер следующего пришедшего.
    seq: u64,
    /// Ждущие, права долей, предохранитель, окно — всё, от чего зависит выбор (node/queue_pick.rs).
    pub(super) line: Line,
    /// Решение 503: действующий темп и здоровье узла.
    rate: Rate,
    /// Решение 503: последняя выдача по вызовам (когда, вызовов) — свободно в when + вызовов / темп.
    prev: Option<(Instant, f64)>,
    /// Решение 503: счётчики сводки в журнал; решение 582 — и пробуждения.
    pub(super) report: Counters,
    /// Решение 582: колокола ждущих и кому звонили последним (node/queue_bell.rs).
    pub(super) bells: Bells,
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

impl State {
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

    /// Выдача места ждущему `key` (он выбран и место свободно): учёт сводки, окна, темпа, предохранителя и долей.
    /// Принимает: ключ, вызовов, цену места, сейчас. Ошибок нет.
    fn grant(&mut self, key: Key, w: f64, cost: Cost, now: Instant) {
        // Н2 критики реализации 582: место по вызовам начинается в ПЛАНОВЫЙ момент «свободно», а не в момент выдачи —
        // выбранный, проспавший до границы таймера (1 мс), оставляет следующему место уже в прошлом, и тот берёт его по
        // звонку без сна. Не раньше «сейчас − TIMER_RES»: средний темп = R, всплеск не больше TIMER_RES.
        let start = self.free_at().unwrap_or(now).max(now.checked_sub(TIMER_RES).unwrap_or(now)).min(now);
        let class = key.0;
        self.line.waiting.remove(&key);
        self.bells.remove(key.1);
        let came = self.line.arrived.remove(&key.1).unwrap_or(now);
        self.report.grant(class, w, now.saturating_duration_since(came));
        self.line.win.note(true, class, w, now);
        if !self.line.waiting.is_empty() {
            // Решение 503: после выдачи ещё ждут — спрос выше темпа (повод поднять темп).
            self.rate.backlog();
        }
        // Аудит С3: место ниже Trade при ждущем Trade — это место предохранителя; следующее — через grace.
        if self.line.shares.grace.is_some()
            && class != Urgency::Trade
            && self.line.first_of(Urgency::Trade).is_some()
        {
            self.line.last_starve = Some(now);
        }
        self.line.account(class);
        match cost {
            Cost::Fixed(step) => {
                self.next = Some(now + step);
                self.prev = None;
            }
            Cost::Calls(w) => self.prev = Some((start, w)),
        }
    }
}

/// Место ждущего в очереди; уходит из очереди при отмене запроса (drop) — чтобы не задерживать других.
struct Ticket<'a> {
    pace: &'a Pace,
    key: Key,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let mut st = self.pace.lock();
        st.line.arrived.remove(&self.key.1);
        st.bells.remove(self.key.1);
        let removed = st.line.waiting.remove(&self.key);
        if removed {
            // Решение 582: ушёл ждущий (возможно, выбранный) — звонок новому выбранному; привратнику — как раньше.
            self.pace.ring(st, Instant::now(), None);
            self.pace.wake.notify_waiters();
        }
    }
}

impl Pace {
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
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
        let now = Instant::now();
        let until = now + pause;
        st.next = Some(st.next.map_or(until, |n| n.max(until)));
        self.ring(st, now, None);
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

    /// Решение 582: снимок очереди — ждущие и старейшее ожидание по классам, пробуждений и выдач с запуска
    /// (сторож расчётов core/calc_pulse.rs через gateway/wait_board.rs; тесты). Ошибок нет.
    pub fn snapshot(&self) -> QueueSnap {
        let st = self.lock();
        st.report.snapshot(&st.line, Instant::now())
    }

    /// Общий путь take_shares и take_calls. Ошибок нет.
    async fn take_inner(&self, class: Urgency, cost: Cost, share: Shares, dynm: Option<Dynamic>) {
        let w = match cost {
            Cost::Calls(w) => w,
            Cost::Fixed(_) => 1.0,
        };
        let (ticket, bell) = {
            let mut st = self.lock();
            let now = Instant::now();
            st.seq += 1;
            let key = (class, st.seq);
            st.line.waiting.insert(key);
            st.line.arrived.insert(key.1, now);
            let bell = st.bells.add(key.1);
            // Инцидент 06.12: настройка изменилась (снята, задана, другое число) — новое правило всем ждущим сразу.
            let mut changed = st.line.shares != share;
            st.line.shares = share;
            if let Some(d) = dynm {
                // Решение 503: темп, его динамика и окно — тоже всем ждущим сразу.
                changed |= st.rate.configure(d.base_rps, d.adapt, now);
                changed |= st.rate.tick(now);
                changed |= st.line.win.span != d.window;
                st.line.win.set_span(d.window, now);
            }
            st.line.win.note(false, class, w, now);
            st.report.arrive(class, w);
            if changed {
                // Решение 582: смена правила (редко) — звонок всем ждущим и привратнику.
                self.ring_all(st, now);
                self.wake.notify_waiters();
            } else {
                // Решение 582: приход — звонок выбранному, только если выбор сменился (Н2 критики).
                self.ring(st, now, Some(key));
            }
            (Ticket { pace: self, key }, bell)
        };
        let mut woke = false;
        loop {
            // Свой колокол: notify_one копит разрешение, звонок до начала ожидания не теряется (G7).
            let wait_until = {
                let mut st = self.lock();
                let now = Instant::now();
                if woke {
                    st.report.woke();
                }
                if st.line.chosen(now) != Some(ticket.key) {
                    // Решение 582 (Б1-а): невыбранный проснулся — звонок выбранному (если звонили не ему).
                    let timer = st.line.starve_timer(ticket.key, now);
                    self.ring(st, now, Some(ticket.key));
                    timer
                } else if st.free_at().is_none_or(|n| n <= now) {
                    st.grant(ticket.key, w, cost, now);
                    // Место отдано — звонок следующему выбранному; привратнику — как раньше.
                    self.ring(st, now, None);
                    self.wake.notify_waiters();
                    return;
                } else {
                    // Решение 582 (Б1-б): выбранный спит до освобождения или до смены выбора по времени.
                    let free = st.free_at();
                    match (free, st.line.next_change(now)) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    }
                }
            };
            match wait_until {
                Some(at) => {
                    tokio::select! {
                        _ = tokio::time::sleep_until(at) => {}
                        _ = bell.notified() => {}
                    }
                }
                None => bell.notified().await,
            }
            woke = true;
        }
    }
}
