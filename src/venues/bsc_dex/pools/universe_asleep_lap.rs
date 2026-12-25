//! Файл: venues/bsc_dex/pools/universe_asleep_lap.rs
//! Что делает: решение 669 — темп и счёт одного круга перепроверки спящих пулов: чтения ложатся ровно по сроку круга, раз в минуту —
//! «перечитано за минуту» в состояние службы и сигнал пачкам, у которых есть пулы к перечитыванию (universe_risen.rs).
//! Кто вызывает: pools/{universe_asleep, universe_thin}.rs, parts_universe.rs (Recheck). От чего зависит: parts_universe.rs,
//! pools/universe_risen.rs, tokio (time). Настройки: нет.

use std::time::Duration;

use alloy_primitives::Address;
use serde::Serialize;
use tokio::time::{Instant, sleep_until};

use crate::gateway::errors::GatewayError;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::universe_risen::Risen;

/// Период счёта «перечитано за минуту» и сигнала пачкам.
const MINUTE: Duration = Duration::from_secs(60);

/// Состояние перепроверки (UniStatus.recheck).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Recheck {
    /// Спит на начало круга: не подключено / подключено, слушается только добавление ликвидности.
    pub asleep: usize,
    pub thin: usize,
    /// Перечитано: в этом круге, за последнюю полную минуту.
    pub read: usize,
    pub minute: usize,
    /// Разбужено перепроверкой с запуска: не подключённых прошло порог / подключённых снова слушается полностью.
    pub woken: usize,
    pub woken_thin: usize,
    /// Перечитано за последний круг: `read` обнуляет следующий круг, а он идёт сразу.
    pub lap_read: usize,
    /// Сколько секунд заняли чтения последнего круга; больше срока — узел или темп не успевают.
    pub lap_s: Option<u64>,
}

/// Один круг: темп, счёт, сбои.
pub(super) struct Lap<'a> {
    pub ctx: &'a Ctx,
    pub u: &'a Universe,
    /// Multicall3 и вызовов в пачке.
    pub at: (Address, usize),
    pub risen: Risen,
    from: Instant,
    every: Duration,
    total: usize,
    done: usize,
    minute: (Instant, usize),
    failed: (usize, Option<String>),
}

impl<'a> Lap<'a> {
    /// Новый круг: `total` пулов за срок `every`. Ошибок нет.
    pub fn new((ctx, u, at): (&'a Ctx, &'a Universe, (Address, usize)), every: Duration, total: usize) -> Lap<'a> {
        let (now, risen) = (Instant::now(), u.reg.depth().held().risen().clone());
        Lap { ctx, u, at, risen, from: now, every, total, done: 0, minute: (now, 0), failed: (0, None) }
    }

    pub fn from(&self) -> Instant {
        self.from
    }

    pub fn done(&self) -> usize {
        self.done
    }

    /// Пачек не прочитано и первая причина. Ошибок нет.
    pub fn failed(&self) -> &(usize, Option<String>) {
        &self.failed
    }

    /// Остаток срока круга. Ошибок нет.
    pub async fn finish(&mut self) {
        self.rest(self.from + self.every).await;
    }

    /// Пулов в одной пачке: у пула обычно два вызова. Ошибок нет.
    pub fn step(&self) -> usize {
        (self.at.1 / 2).max(1)
    }

    /// Пачка не прочитана — до следующего круга. Ошибок нет.
    pub fn fail(&mut self, e: &GatewayError) {
        self.failed.0 += 1;
        self.failed.1.get_or_insert_with(|| e.message.clone());
    }

    /// Прочитано ещё `n`: учёт и пауза до своего места в сроке круга. Ошибок нет.
    pub async fn read(&mut self, n: usize) {
        self.done += n;
        self.minute.1 += n;
        let part = self.done as f64 / self.total.max(self.done).max(1) as f64;
        self.rest(self.from + self.every.mul_f64(part)).await;
    }

    /// Пауза до `until`; каждую минуту — счёт и сигнал пачкам. Ошибок нет.
    async fn rest(&mut self, until: Instant) {
        loop {
            let edge = self.minute.0 + MINUTE;
            if until.max(Instant::now()) < edge {
                return sleep_until(until).await;
            }
            sleep_until(edge).await;
            self.tick();
        }
    }

    fn tick(&mut self) {
        let n = self.minute.1;
        self.minute = (Instant::now(), 0);
        self.risen.announce();
        let thin = self.risen.woken();
        self.u.note(|s| (s.recheck.read, s.recheck.minute, s.recheck.woken_thin) = (self.done, n, thin));
    }
}
