//! Файл: venues/bsc_dex/check/router_scan_book.rs
//! Что делает: решение 625 (К31) — память фонового поиска (check/router_scan.rs) об одной DEX: на каком роутере и коде, есть ли
//! пара, пускающая только роутер, прошёл ли образец, какие пары проверены, на каких узел ответил сбоем и до какого времени пауза.
//! Чистые правила: кого спрашивать (due), в каком порядке (rank), ждать ли (held).
//! Кто вызывает: check/router_scan.rs. От чего зависит: core/types (PoolRef). Настройки: нет (пауза — параметром).

use std::collections::HashSet;

use alloy_primitives::{Address, B256};
use tokio::time::Instant;

use crate::core::types::PoolRef;

/// Память о DEX (см. шапку).
#[derive(Default)]
pub struct Dex {
    pub router: Address,
    pub code: B256,
    /// Есть пара, пускающая только роутер.
    pub closed: bool,
    /// Образец принял прямой обмен.
    pub passed: bool,
    pub seen: HashSet<PoolRef>,
    pub failed: HashSet<PoolRef>,
    /// Сбой узла на роутере: до какого времени пауза; None — до полного прохода.
    wait: Option<(Address, Option<Instant>)>,
}

impl Dex {
    /// Роутер и его код: сменилось одно из них — память с начала. Ошибок нет.
    pub fn on(&mut self, router: Address, code: B256) {
        if (self.router, self.code) != (router, code) {
            *self = Dex { router, code, ..Dex::default() };
        }
    }

    /// Проверять ли пару `r`. `marked` — признак стоит, `full` — проход по интервалу. Ошибок нет.
    pub fn due(&self, marked: bool, r: &PoolRef, full: bool) -> bool {
        let new = !self.seen.contains(r);
        if marked {
            full || new
        } else {
            new && (self.closed || !self.passed)
        }
    }

    /// Очередь пары: со сбоем узла — последней, с признаком — первой. Ошибок нет.
    pub fn rank(&self, marked: bool, r: &PoolRef) -> (bool, bool) {
        (self.failed.contains(r), !marked)
    }

    /// Идёт ли пауза после сбоя узла. Сменился dex.router — паузы нет. Ошибок нет.
    pub fn held(&self, router: Address, now: Instant) -> bool {
        self.wait.is_some_and(|(r, t)| r == router && t.is_none_or(|t| now < t))
    }

    /// Итог прохода по DEX: сбой — пауза до `until` (None — до полного прохода), иначе паузы нет. Ошибок нет.
    pub fn hold(&mut self, router: Address, failed: bool, until: Option<Instant>) {
        self.wait = failed.then_some((router, until));
    }

    /// Когда повтор после сбоя. None — не назначен. Ошибок нет.
    pub fn again(&self) -> Option<Instant> {
        self.wait.and_then(|w| w.1)
    }
}

#[cfg(test)]
#[path = "router_scan_tests.rs"]
mod tests;
