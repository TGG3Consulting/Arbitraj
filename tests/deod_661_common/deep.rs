//! Файл: tests/deod_661_common/deep.rs
//! Что делает: самый полный стакан площадки стенда (решение 751): обычный показывает первые `top` строк, остальное — отдельным
//! запросом; каждый запрос записан. Ступени, отказ и задержку ответа задаёт тест.
//! Кто вызывает: tests/deod_661_common/{shop,venue}.rs, tests/deep_*_751.rs.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use arb::core::types::*;
use arb::gateway::deep_book::{self, Deeper};
use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::frozen::QuoteSnapshot;

use super::shop::{Bids, Shop};

#[derive(Default)]
pub struct Deep {
    top: AtomicUsize,
    steps: Mutex<&'static [u32]>,
    /// Сколько строк просили в каждом запросе.
    pub asked: Mutex<Vec<u32>>,
    pub refuse: Mutex<Option<ErrorCode>>,
    /// Стаканы, которые встанут на бирже после каждого следующего ответа (рынок двинулся).
    pub after: Mutex<VecDeque<Bids>>,
    /// Ответ готов (строки уже прочитаны), но ждёт `go`.
    pub hold: AtomicBool,
    pub go: tokio::sync::Notify,
}

impl Deep {
    /// Обычный стакан — `top` строк, глубже — ступени `steps`.
    pub fn set(&self, top: usize, steps: &'static [u32]) {
        self.top.store(top, Ordering::SeqCst);
        *self.steps.lock().unwrap() = steps;
    }

    pub fn top(&self) -> usize {
        match self.top.load(Ordering::SeqCst) {
            0 => usize::MAX,
            n => n,
        }
    }

    pub fn deeper(&self, seen: usize, rest: bool) -> Deeper {
        deep_book::deeper(seen, rest, Some(self.top() as u64), *self.steps.lock().unwrap())
    }

    pub fn asked(&self) -> Vec<u32> {
        self.asked.lock().unwrap().clone()
    }
}

/// Ответ на запрос `rows` строк: стакан — на момент запроса.
pub async fn quote(s: &Shop, a: &Asset, side: Side, rows: u32) -> GatewayResult<QuoteSnapshot> {
    let d = &s.0.deep;
    let sent = chrono::Utc::now();
    let mut x = s.full(a, side);
    x.book.bids.truncate(rows as usize);
    d.asked.lock().unwrap().push(rows);
    if d.hold.load(Ordering::SeqCst) {
        d.go.notified().await;
    }
    if let Some(b) = d.after.lock().unwrap().pop_front() {
        *s.0.bids.lock().unwrap() = b;
    }
    if let Some(code) = *d.refuse.lock().unwrap() {
        return Err(GatewayError::new(code, None, "составлено по формату: отказ стакана"));
    }
    Ok(deep_book::snapshot(x, sent, rows, rows))
}
