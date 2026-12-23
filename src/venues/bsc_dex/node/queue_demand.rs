//! Файл: venues/bsc_dex/node/queue_demand.rs
//! Что делает: делёж мест очереди узла по реальному спросу (решение 503, часть 2). Скользящее окно
//! (bsc.node_demand_window_ms) считает по каждому классу (gateway/urgency.rs) вызовы спроса (пришло в очередь) и вызовы
//! выдачи (получило место). При запасе темпа порядок не важен — места получают все. При нехватке очередное место:
//!   (1) Trade — сразу (путь сделки);
//!   (2) минимум Background и Verify: ждёт и его выдача в окне меньше bsc.node_background_share_pct /
//!      bsc.node_verify_share_pct % всей выдачи окна — место ему (старые доли — нижняя граница, не фиксированная доля);
//!   (3) Check (чтения каждого блока, лента квитанций) — его спрос конечен на блок, поэтому он получает ровно сколько
//!      просит и успевает до следующего блока;
//!   (4) остаток — Quote / Background / Verify пропорционально спросу: место ждущему классу с наименьшей долей
//!      «выдано / спрос» в окне (равенство — по порядку классов).
//! Внутри класса — самый долго ждущий (меньший номер прихода). Никто не получает ноль: предохранитель
//! bsc.node_starve_guard_ms (node/queue.rs) работает поверх этого выбора.
//! Кто вызывает: node/queue_pick.rs (Line::chosen), node/queue.rs (учёт прихода и выдачи).
//! От чего зависит: gateway/urgency.rs, node/queue.rs (Shares), node/queue_pick.rs (first_in), tokio (время).
//! Настройки: нет своих — окно и доли приходят от node/pace.rs.

use std::collections::{BTreeSet, VecDeque};
use std::time::Duration;

use tokio::time::Instant;

use super::queue::Shares;
use crate::gateway::urgency::Urgency;

/// Все классы по порядку очереди.
pub const CLASSES: [Urgency; 5] = [
    Urgency::Trade,
    Urgency::Check,
    Urgency::Quote,
    Urgency::Background,
    Urgency::Verify,
];

/// Номер класса в массивах учёта. Ошибок нет.
pub fn idx(c: Urgency) -> usize {
    match c {
        Urgency::Trade => 0,
        Urgency::Check => 1,
        Urgency::Quote => 2,
        Urgency::Background => 3,
        Urgency::Verify => 4,
    }
}

/// Скользящее окно спроса и выдачи по классам (в вызовах JSON-RPC).
#[derive(Debug, Default)]
pub struct Window {
    /// bsc.node_demand_window_ms; None — делёж по спросу выключен.
    pub span: Option<Duration>,
    /// (время, выдача ли, класс, вызовов).
    ev: VecDeque<(Instant, bool, usize, f64)>,
    pub demand: [f64; 5],
    pub given: [f64; 5],
}

impl Window {
    /// Убирает события старше окна. Ошибок нет.
    fn prune(&mut self, now: Instant) {
        let Some(span) = self.span else {
            self.ev.clear();
            self.demand = [0.0; 5];
            self.given = [0.0; 5];
            return;
        };
        while let Some(&(t, g, c, w)) = self.ev.front() {
            if now.saturating_duration_since(t) <= span {
                break;
            }
            self.ev.pop_front();
            let a = if g { &mut self.given } else { &mut self.demand };
            a[c] = (a[c] - w).max(0.0);
        }
    }

    /// Учёт прихода (`given` = false) или выдачи (true): класс, вызовов, сейчас. Окно выключено — ничего. Ошибок нет.
    pub fn note(&mut self, given: bool, class: Urgency, w: f64, now: Instant) {
        self.prune(now);
        if self.span.is_none() {
            return;
        }
        let c = idx(class);
        self.ev.push_back((now, given, c, w));
        if given {
            self.given[c] += w;
        } else {
            self.demand[c] += w;
        }
    }

    /// Новая длина окна (на лету). Ошибок нет.
    pub fn set_span(&mut self, span: Option<Duration>, now: Instant) {
        self.span = span;
        self.prune(now);
    }

    /// Кто получит следующее место по спросу (см. шапку; предохранитель — у вызывающего). Принимает: ждущие, доли.
    /// Возвращает: ключ ждущего или None (никто не ждёт). Ошибок нет.
    pub fn pick(&self, waiting: &BTreeSet<(Urgency, u64)>, sh: &Shares) -> Option<(Urgency, u64)> {
        // Решение 582: первый ждущий класса — range по BTreeSet (O(log N)), как node/queue_pick.rs first_in.
        let first = |c: Urgency| super::queue_pick::first_in(waiting, c);
        if let Some(k) = first(Urgency::Trade) {
            return Some(k);
        }
        let total: f64 = self.given.iter().sum();
        for (c, pct) in [(Urgency::Background, sh.background), (Urgency::Verify, sh.verify)] {
            if pct > 0.0
                && self.given[idx(c)] < pct / 100.0 * total
                && let Some(k) = first(c)
            {
                return Some(k);
            }
        }
        if let Some(k) = first(Urgency::Check) {
            return Some(k);
        }
        [Urgency::Quote, Urgency::Background, Urgency::Verify]
            .into_iter()
            .filter_map(|c| first(c).map(|k| (k, self.given[idx(c)] / self.demand[idx(c)].max(f64::MIN_POSITIVE))))
            // min_by сохраняет первый при равенстве — порядок классов.
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    }
}
