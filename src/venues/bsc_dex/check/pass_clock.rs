//! Файл: venues/bsc_dex/check/pass_clock.rs
//! Что делает: решение 617 — сколько живёт «проходит» пула с крючком (exec/executor/pool_pass.rs) и часы проходов проб:
//! срок = 2 × наибольший цикл: из двух последних (проход и пауза после него — hooks.recheck_interval_s на его конец) и
//! идущего (сколько уже идёт проход + интервал сейчас). Факт поэтому
//! переживает не меньше двух настоящих циклов: проход длиннее интервала (медленный узел, много кошельков) рабочие пулы по
//! кругу не закрывает; пул, который два прохода подряд не удалось перепробовать, закрывается. Смена кода крючка закрывает
//! сразу, срок тут ни при чём (check/hook_code.rs).
//!
//! Часы — свои у рынка и у вселенной DEX ↔ DEX одной площадки (Clock.universe): у каждого свои проходы (check/pass_cycle.rs).
//! Проход прерван (пересборка подписки) — его длина засчитана, прежняя не забыта; простой между подписками сроку не добавляет.
//! Кто вызывает: check/{pass_cycle, pass_pool}.rs, exec/executor/{pool_pass, pass_line}.rs, тесты.
//! От чего зависит: check/hook_code.rs (снимок отпечатков).
//! Настройки: нет (hooks.recheck_interval_s передаёт вызывающий).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use arc_swap::ArcSwap;
use tokio::time::Instant;

use super::hook_code::{self, Ident};

/// Чьи часы: площадка DEX и вселенная ли это.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Clock {
    pub venue: &'static str,
    pub universe: bool,
}

/// Состояние часов.
#[derive(Debug, Clone, Copy, Default)]
struct Lap {
    interval: Duration,
    /// Начало идущего прохода.
    since: Option<Instant>,
    /// Два последних цикла: длина прохода и пауза после него. Интервал уменьшили на лету — прежние циклы помнят
    /// старый: пулы не закрываются, пока их не перепробует новый проход.
    last: [Duration; 2],
}

static LAPS: LazyLock<ArcSwap<HashMap<Clock, Lap>>> = LazyLock::new(Default::default);

/// Идущий полный проход: done — окончен; отпущен без done — прерван.
pub struct Pass {
    clock: Clock,
    since: Instant,
    done: bool,
}

impl Clock {
    fn lap(self) -> Lap {
        LAPS.load().get(&self).copied().unwrap_or_default()
    }

    fn set(self, f: impl Fn(Lap) -> Lap) {
        LAPS.rcu(|m| {
            let mut next = (**m).clone();
            next.insert(self, f(m.get(&self).copied().unwrap_or_default()));
            next
        });
    }

    /// Интервал проб (hooks.recheck_interval_s) — перед каждой пробой пула с крючком; тот же — без записи. Ошибок нет.
    pub fn every(self, interval: Duration) {
        if self.lap().interval != interval {
            self.set(|l| Lap { interval, ..l });
        }
    }

    /// Полный проход начался. Возвращает: проход — держать до его конца. Ошибок нет.
    pub fn begin(self) -> Pass {
        let since = Instant::now();
        self.set(|l| Lap { since: Some(since), ..l });
        Pass { clock: self, since, done: false }
    }

    /// Срок факта сейчас. Ошибок нет.
    pub fn term(self) -> Duration {
        let l = self.lap();
        let run = l.since.map_or(Duration::ZERO, |s| s.elapsed());
        (run + l.interval).max(l.last[0]).max(l.last[1]) * 2
    }
}

impl Pass {
    /// Сколько идёт проход. Ошибок нет.
    pub fn length(&self) -> Duration {
        self.since.elapsed()
    }

    /// Проход окончен. Возвращает: его длину. Ошибок нет.
    pub fn done(mut self) -> Duration {
        self.done = true;
        self.length()
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        let (len, done, mine) = (self.length(), self.done, self.since);
        // Прерванный прежних длин не вытесняет: его пулы ещё не перепробованы.
        let last = |l: Lap| match (len + l.interval, l.last) {
            (cycle, [a, _]) if done => [cycle, a],
            (cycle, [a, b]) => [cycle.max(a), b],
        };
        // Новая подписка могла начать свой проход раньше, чем прежняя задача отпустила этот, — его начало не трогаем.
        self.clock.set(|l| Lap { since: l.since.filter(|s| *s != mine), last: last(l), ..l });
    }
}

/// Привязка факта пула с крючком: отпечаток кода крючка на пробе, начало пробы и чьи часы.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    pub clock: Clock,
    pub ident: Ident,
    pub at: Instant,
}

impl Bound {
    /// Срок факта вышел. Ошибок нет.
    pub fn old(&self) -> bool {
        self.at.elapsed() >= self.clock.term()
    }

    /// Привязка действует: у крючка в снимке тот же отпечаток и срок не вышел. Ошибок нет.
    pub fn holds(&self) -> bool {
        hook_code::get(self.clock.venue, self.ident.hook).is_some_and(|s| !s.stale && s.ident == self.ident) && !self.old()
    }
}
