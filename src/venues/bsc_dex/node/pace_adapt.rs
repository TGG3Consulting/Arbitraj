//! Файл: venues/bsc_dex/node/pace_adapt.rs
//! Что делает: динамический темп узла HTTP по здоровью узла (решение 503, «динамическая очередь узла», часть 1).
//! Раз в период (bsc.node_rps_adjust_ms) смотрит здоровье узла за прошедший период:
//!   • среднее время ответа узла на запрос (node/pace.rs run — время send) ≤ bsc.node_latency_norm_ms;
//!   • наибольший возраст головы за период (node/head_age.rs time_of_new_head; часы сервера − время блока, BEP-520)
//!     ≤ bsc.node_head_age_norm_ms (задана — проверяется; замер есть, только когда задан feed.max_block_age_ms);
//!   • ни одного ответа «превышен лимит» (HTTP 429, ErrorCode::RateLimited).
//! Узел здоров и в периоде был спрос сверх темпа (кто-то ждал места) — темп + шаг (bsc.node_rps_step), не выше
//! bsc.node_rps_max. Узел нездоров — темп − шаг, не ниже bsc.node_rps_min. Здоров, но никто не ждал — темп не
//! меняется (поднимать без спроса — только копить залп на будущее). Стартовое значение — bsc.node_http_rps (в пределах
//! [min, max]); динамика выключена (не задана любая из min, max, step, adjust_ms, latency_norm_ms) — темп ровно
//! bsc.node_http_rps, как раньше.
//! Кто вызывает: node/queue.rs (State.rate: configure при каждом входе, tick, замеры).
//! От чего зависит: tokio (время).
//! Настройки: нет своих — значения приходят от node/pace_policy.rs.

use std::time::Duration;

use tokio::time::Instant;

/// Пределы и пороги динамического темпа (все — настройки площадки, node/pace_policy.rs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Adapt {
    /// bsc.node_rps_min — нижний предел, вызовов/с.
    pub min: f64,
    /// bsc.node_rps_max — верхний предел, вызовов/с.
    pub max: f64,
    /// bsc.node_rps_step — шаг изменения, вызовов/с.
    pub step: f64,
    /// bsc.node_rps_adjust_ms — период решения.
    pub period: Duration,
    /// bsc.node_latency_norm_ms — норма среднего времени ответа.
    pub latency_norm: Duration,
    /// bsc.node_head_age_norm_ms — норма возраста головы, мс (None — не проверяется).
    pub age_norm: Option<i64>,
}

/// Текущий темп и замеры здоровья за период.
#[derive(Debug, Default)]
pub struct Rate {
    /// Действующий темп, вызовов/с (0 — ещё не задан).
    pub cur: f64,
    cfg: Option<Adapt>,
    /// Начало текущего периода.
    since: Option<Instant>,
    lat_sum: Duration,
    lat_n: u64,
    /// Наибольший возраст головы за период, мс.
    age_max: Option<i64>,
    limited: bool,
    backlog: bool,
    /// Итог последнего решения: здоров ли узел (для отчёта).
    pub healthy: Option<bool>,
    /// Последние значения здоровья (для отчёта): среднее время ответа и наибольший возраст головы прошлого периода.
    pub last_latency: Option<Duration>,
    pub last_age: Option<i64>,
}

impl Rate {
    /// Применяет настройки (зовётся при каждом входе в очередь). Принимает: bsc.node_http_rps, динамику, сейчас.
    /// Возвращает: true — действующий темп изменился (надо разбудить ждущих). Ошибок нет.
    pub fn configure(&mut self, base: f64, cfg: Option<Adapt>, now: Instant) -> bool {
        let before = self.cur;
        match cfg {
            None => self.cur = base,
            Some(a) => {
                if self.cfg.is_none() {
                    // Динамика включилась — старт с bsc.node_http_rps, новый период.
                    self.cur = base;
                    self.reset(now);
                }
                self.cur = self.cur.clamp(a.min, a.max.max(a.min));
            }
        }
        self.cfg = cfg;
        self.cur != before
    }

    /// Динамика включена. Ошибок нет.
    pub fn dynamic(&self) -> Option<Adapt> {
        self.cfg
    }

    fn reset(&mut self, now: Instant) {
        self.since = Some(now);
        self.lat_sum = Duration::ZERO;
        self.lat_n = 0;
        self.age_max = None;
        self.limited = false;
        self.backlog = false;
    }

    /// Замер времени ответа узла на один запрос. Ошибок нет.
    pub fn latency(&mut self, d: Duration) {
        self.lat_sum += d;
        self.lat_n += 1;
    }

    /// Замер возраста головы, мс. Ошибок нет.
    pub fn head_age(&mut self, ms: i64) {
        self.age_max = Some(self.age_max.map_or(ms, |a| a.max(ms)));
    }

    /// Узел ответил «превышен лимит». Ошибок нет.
    pub fn limited(&mut self) {
        self.limited = true;
    }

    /// Место отдано, а в очереди ещё ждут — спрос выше темпа. Ошибок нет.
    pub fn backlog(&mut self) {
        self.backlog = true;
    }

    /// Решение по итогам периода, если он истёк. Принимает: сейчас. Возвращает: true — темп изменился. Ошибок нет.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(a) = self.cfg else { return false };
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < a.period {
            return false;
        }
        let avg = (self.lat_n > 0).then(|| self.lat_sum / self.lat_n as u32);
        let lat_ok = avg.is_none_or(|d| d <= a.latency_norm);
        let age_ok = match (a.age_norm, self.age_max) {
            (Some(n), Some(m)) => m <= n,
            _ => true,
        };
        let healthy = !self.limited && lat_ok && age_ok;
        let before = self.cur;
        if !healthy {
            self.cur = (self.cur - a.step).max(a.min);
        } else if self.backlog {
            self.cur = (self.cur + a.step).min(a.max.max(a.min));
        }
        self.healthy = Some(healthy);
        self.last_latency = avg;
        self.last_age = self.age_max;
        self.reset(now);
        self.cur != before
    }
}
