//! Файл: venues/bsc_dex/node/queue_pick.rs
//! Что делает: выбор следующего ждущего очереди узла (решения 61, 501, 503) — вынесен из node/queue.rs (решение 582,
//! часть A). Ждущие — BTreeSet (класс, номер прихода): первый ждущий класса — `range((c, 0)..=(c, MAX)).next()`
//! (O(log N)), а не перебор всех; предохранитель решения 501 — меньший номер среди первых ждущих классов ниже Trade
//! (CLASSES[1..], queue_demand.rs) — это тот же самый долго ждущий ниже Trade, что min_by_key по всем (номер растёт с
//! приходом); «ждёт ли класс» для долей — через first_of. Порядок выдачи побайтно прежний (тест
//! tests/bsc_dex_queue_pick_582.rs — копия прежнего обхода против нового на 10⁴ рядах).
//! Решение 582 (Б1 критика): выбор зависит от времени только через предохранитель (arrived + grace, last_starve +
//! grace). next_change — ближайший момент, когда выбор может смениться по времени (будильник выбранного, queue.rs);
//! starve_timer — таймер голодания невыбранного: только у старейшего ниже Trade (только его может выбрать
//! предохранитель), остальным таймер ничего не меняет — без них нет стада пробуждений раз в grace.
//! Правила выбора: (1) предохранитель — задан grace (bsc.node_starve_guard_ms) и с последнего места предохранителя
//! прошло не меньше grace: самый долго ждущий ниже Trade, если он ждёт не меньше grace (инцидент 06.12.2026 — не по
//! порядку класса); (2) окно спроса задано — node/queue_demand.rs pick; (3) иначе права долей: при grace ждёт Trade —
//! ему; право фона ≥ 1 и фон ждёт — фону; право сверки ≥ 1 и Verify ждёт — ему; иначе первый по порядку.
//! Кто вызывает: node/queue.rs (State.line), node/queue_bell.rs (ring), node/queue_report.rs (snapshot),
//! tests/bsc_dex_queue_pick_582.rs.
//! От чего зависит: gateway/urgency.rs, node/queue.rs (Shares), node/queue_demand.rs (Window, CLASSES), tokio (время).
//! Настройки: нет своих (доли, grace, окно приходят от node/pace.rs через queue.rs).

use std::collections::{BTreeSet, HashMap};

use tokio::time::Instant;

use super::queue::Shares;
use super::queue_demand::{CLASSES, Window};
use crate::gateway::urgency::Urgency;

/// Ключ ждущего: (класс, номер прихода).
pub type Key = (Urgency, u64);

/// Часть состояния очереди, от которой зависит выбор. Поля открыты для теста эквивалентности (T1, решение 582).
#[derive(Default)]
pub struct Line {
    /// Ждущие места: (класс, номер прихода).
    pub waiting: BTreeSet<Key>,
    /// Решение 501: время прихода ждущего (по номеру) — для предохранителя.
    pub arrived: HashMap<u64, Instant>,
    /// Аудит С3: когда предохранитель последний раз отдал место ниже Trade при ждущем Trade.
    pub last_starve: Option<Instant>,
    /// Инцидент 06.12: действующие доли и grace — из последнего take_shares.
    pub shares: Shares,
    /// Решение 503: окно спроса по классам.
    pub win: Window,
    /// Накопленное право фона на место (доля фона).
    pub credit: f64,
    /// Накопленное право сверки (класс Verify).
    pub credit_v: f64,
}

/// Прибавка права за одно место, отданное другому, при доле `share` %. Ошибок нет.
fn gain(share: f64) -> f64 {
    if share >= 100.0 { 1.0 } else { share / (100.0 - share) }
}

/// Первый (самый долго ждущий) класса во множестве ждущих — O(log N). Ошибок нет.
pub fn first_in(waiting: &BTreeSet<Key>, class: Urgency) -> Option<Key> {
    waiting.range((class, 0)..=(class, u64::MAX)).next().copied()
}

impl Line {
    /// Первый ждущий класса. Ошибок нет.
    pub fn first_of(&self, class: Urgency) -> Option<Key> {
        first_in(&self.waiting, class)
    }

    /// Самый долго ждущий ниже Trade (меньший номер среди первых ждущих классов ниже Trade). Ошибок нет.
    pub fn oldest_below_trade(&self) -> Option<Key> {
        CLASSES[1..].iter().filter_map(|c| self.first_of(*c)).min_by_key(|(_, n)| *n)
    }

    /// Кто получит следующее место (см. шапку). Принимает: сейчас. Возвращает: ключ или None (никто не ждёт).
    /// Ошибок нет.
    pub fn chosen(&self, now: Instant) -> Option<Key> {
        if let Some(k) = self.guarded(now) {
            return Some(k);
        }
        if self.win.span.is_some() {
            return self.win.pick(&self.waiting, &self.shares);
        }
        self.by_credit()
    }

    /// Когда открывается предохранитель для старейшего ниже Trade: max(arrived + g, last_starve + g). None — grace нет
    /// или ниже Trade никто не ждёт. Ошибок нет.
    fn guard_opens(&self) -> Option<Instant> {
        let g = self.shares.grace?;
        let (_, n) = self.oldest_below_trade()?;
        let mine = *self.arrived.get(&n)? + g;
        Some(self.last_starve.map_or(mine, |l| mine.max(l + g)))
    }

    /// Решение 582 (Б1-б): ближайший момент после `now`, когда выбор может смениться по времени (открытие
    /// предохранителя). None — по времени не сменится (grace нет, ниже Trade никто не ждёт или уже открыт). Ошибок нет.
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        self.guard_opens().filter(|t| *t > now)
    }

    /// Таймер голодания невыбранного ждущего: только у старейшего ниже Trade и только в будущем (см. шапку).
    /// Принимает: ключ ждущего, сейчас. Возвращает: когда перепроверить себя или None (ждать колокол). Ошибок нет.
    pub fn starve_timer(&self, key: Key, now: Instant) -> Option<Instant> {
        if key.0 == Urgency::Trade || self.oldest_below_trade() != Some(key) {
            return None;
        }
        self.next_change(now)
    }

    /// Предохранитель решения 501: самый долго ждущий ниже Trade, ждущий не меньше grace. Ошибок нет.
    fn guarded(&self, now: Instant) -> Option<Key> {
        let g = self.shares.grace?;
        if self.last_starve.is_some_and(|t| now.saturating_duration_since(t) < g) {
            return None;
        }
        self.oldest_below_trade().filter(|(_, n)| {
            self.arrived
                .get(n)
                .is_some_and(|t| now.saturating_duration_since(*t) >= g)
        })
    }

    /// Выбор по правам долей (решения 61, 501). Ошибок нет.
    fn by_credit(&self) -> Option<Key> {
        if self.shares.grace.is_some()
            && let Some(k) = self.first_of(Urgency::Trade)
        {
            return Some(k);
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

    /// Учёт отданного места для долей фона и сверки. Принимает: кому отдано. Ошибок нет.
    pub fn account(&mut self, given: Urgency) {
        let share = self.shares;
        // Решение 501: при строгом приоритете Trade права копятся только за места, отданные не Trade.
        if share.grace.is_some() && given == Urgency::Trade {
            return;
        }
        let bg = self.first_of(Urgency::Background).is_some();
        let vf = self.first_of(Urgency::Verify).is_some();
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
