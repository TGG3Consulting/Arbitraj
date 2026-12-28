//! Файл: core/deep_book_mem.rs
//! Что делает: решение 751 — память самого полного стакана по (площадка, тикер площадки) и решение «брать снимок, спросить
//! биржу или остаться на обычном стакане» (look). Отдельно от памяти exec_book.rs: там снимок REST берётся раньше потока.
//! • Снимок годен не дольше venue.book_stale_ms от отправки запроса и пока видимая часть потока не хуже: те же монеты по строкам
//!   потока дают не меньше, чем по снимку. Хуже — рынок просел: снимок не берётся, один новый запрос в этом же окне.
//! • Окно запроса — venue.book_stale_ms, и когда «не хватило и в полном». Сбой держит длинное окно (exec_book_fail.rs window).
//! • Наш ордер (forget) снимает снимок и окно; номер поколения не даёт положить ответ, ушедший до ордера: в нём съеденные нами
//!   строки. Окно сбоя остаётся.
//! • Ступень Binance помнится по числу строк, которое понадобилось (step): с 1000 заново не начинаем.
//! • Нажатие человека обходит окна, кроме паузы после 429.
//! Кто вызывает: core/deep_book.rs; Inner.deep_books (inner.rs). От чего зависит: gateway (deep_book, frozen), core/types.
//! Настройки: своих нет — сроки передаёт deep_book.rs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{OrderBook, VenueId};
use crate::gateway::frozen::{QuoteSnapshot, walk};

/// Ключ: (площадка, тикер площадки).
pub(super) type Key = (VenueId, String);
pub type Cache = Mutex<Books>;

#[derive(Default)]
pub struct Books {
    pub(super) slots: HashMap<Key, Slot>,
    /// Один запрос на ключ: параллельные вызовы ждут его.
    pub(super) flights: HashMap<Key, Arc<tokio::sync::Mutex<()>>>,
}

#[derive(Default)]
pub(super) struct Slot {
    /// Номер поколения: +1 после каждого нашего ордера.
    epoch: u64,
    /// Снимок, когда отправлен запрос и какой кадр потока был у ядра в тот момент.
    snap: Option<(QuoteSnapshot, Instant, DateTime<Utc>)>,
    /// Последний запрос: когда отправлен и сколько строк.
    sent: Option<(Instant, u32)>,
    /// Лишний запрос этого окна (снимок стал негоден) уже был.
    again: bool,
    /// Последний сбой: когда, 429 ли, почему.
    fail: Option<(Instant, bool, String)>,
    /// Сколько строк понадобилось в прошлый раз.
    need: usize,
    pub(super) view: Option<View>,
}

/// Что видно на бирже при нехватке обычного стакана.
#[derive(Debug, Clone, Default)]
pub struct View {
    /// Строк покупателей в стакане, по которому решали.
    pub rows: usize,
    /// Сколько строк просили у самого полного; None — взят обычный.
    pub asked: Option<u32>,
    /// Ниже покупателей нет: стакан пришёл весь.
    pub whole: bool,
    /// Почему самый полный стакан не взят.
    pub why: Option<String>,
}

/// Что нужно и на каких условиях.
pub(super) struct Want<'a> {
    /// Обычный стакан, которого не хватило.
    pub first: &'a OrderBook,
    pub qty: Decimal,
    /// Ступени биржи по возрастанию, не пусто (gateway/deep_book.rs).
    pub steps: &'static [u32],
    /// venue.book_stale_ms.
    pub stale: Duration,
    /// Окно после сбоя (не короче stale).
    pub fail: Duration,
    /// «Ожидание»: котировка на каждый тик — самая дорогая ступень не чаще окна fail.
    pub rare: bool,
    /// Нажал человек.
    pub manual: bool,
}

/// Решение look.
pub(super) enum Look {
    /// Взять этот снимок.
    Use(QuoteSnapshot),
    /// Остаться на обычном стакане; почему.
    Keep(String),
    /// Спросить биржу: номер поколения и сколько строк.
    Ask(u64, u32),
}

/// Сколько монет в строках покупателей. Ошибок нет.
pub(super) fn coins(b: &OrderBook) -> Decimal {
    b.bids.iter().map(|l| l.qty).sum()
}

/// Сколько строк нужно на количество. None — не хватает. Ошибок нет.
fn rows_for(b: &OrderBook, qty: Decimal) -> Option<usize> {
    let mut left = qty;
    let i = b.bids.iter().position(|l| {
        left -= l.qty;
        left <= Decimal::ZERO
    });
    i.map(|i| i + 1)
}

impl Slot {
    /// Что делает: решение по памяти (шапка). Принимает: условия, сейчас. Возвращает: Look; Ask отмечает запрос. Ошибок нет.
    pub(super) fn look(&mut self, w: &Want<'_>, now: Instant) -> Look {
        self.snap = self.snap.take().filter(|x| now.duration_since(x.1) <= w.stale);
        let holds = |(t, limited, _): &&(Instant, bool, String)| {
            now.duration_since(*t) < w.fail && (*limited || !w.manual)
        };
        let failed = self.fail.as_ref().filter(holds).map(|x| x.2.clone());
        if let Some((s, _, seen)) = &self.snap {
            if good(s, *seen, w.first) {
                let (s, next) = (s.clone(), next(s, w.steps, w.qty).filter(|_| failed.is_none()));
                return next.map_or(Look::Use(s), |rows| self.ask(rows, now));
            }
            if let Some(why) = failed {
                return Look::Keep(why);
            }
            if self.again && !w.manual {
                return Look::Keep("стакан ушёл вниз быстрее, чем бот его читает".into());
            }
            self.again = true;
            self.snap = None;
            return self.ask(self.step(w.steps), now);
        }
        if let Some(why) = failed {
            return Look::Keep(why);
        }
        if let (Some((t, rows)), false) = (self.sent, w.manual) {
            let dear = w.rare && w.steps.len() > 1 && w.steps.last() == Some(&rows);
            let window = if dear { w.stale.max(w.fail) } else { w.stale };
            if now.duration_since(t) <= window {
                return Look::Keep(format!("прошлый запрос меньше {} мс назад", window.as_millis()));
            }
        }
        self.again = false;
        self.ask(self.step(w.steps), now)
    }

    /// Отметить запрос. Ошибок нет.
    fn ask(&mut self, rows: u32, now: Instant) -> Look {
        self.sent = Some((now, rows));
        Look::Ask(self.epoch, rows)
    }

    /// Первая ступень, которой хватило бы в прошлый раз; не хватает ни одной — последняя. Ошибок нет.
    fn step(&self, steps: &[u32]) -> u32 {
        let fit = steps.iter().find(|r| **r as usize >= self.need);
        fit.or(steps.last()).copied().unwrap_or_default()
    }

    /// Кладёт ответ биржи. Принимает: номер поколения запроса, снимок, время отправки, обычный стакан, количество. Возвращает:
    /// false — пока ждали ответ, ушёл наш ордер: снимок не годен и в память не попал. Ошибок нет.
    pub(super) fn put(&mut self, epoch: u64, s: &QuoteSnapshot, at: Instant, first: &OrderBook, qty: Decimal) -> bool {
        if epoch != self.epoch {
            return false;
        }
        self.fail = None;
        let whole = s.asked().is_some_and(|a| a.whole);
        let short = if whole { 0 } else { usize::MAX };
        self.need = s.book().and_then(|b| rows_for(b, qty)).unwrap_or(short);
        self.snap = Some((s.clone(), at, first.received_at));
        true
    }

    /// Запоминает сбой запроса. Ошибок нет.
    pub(super) fn failed(&mut self, now: Instant, limited: bool, why: String) {
        self.fail = Some((now, limited, why));
    }

    /// Наш ордер ушёл: снимок, окно и ответы в пути больше не годятся. Ошибок нет.
    pub(super) fn forget(&mut self) {
        self.epoch += 1;
        self.snap = None;
        self.sent = None;
        self.again = false;
    }
}

/// Следующая ступень, если снимка не хватает, а стакан в нём не весь. Ошибок нет.
pub(super) fn next(s: &QuoteSnapshot, steps: &[u32], qty: Decimal) -> Option<u32> {
    let a = s.asked().filter(|a| !a.whole)?;
    let short = rows_for(s.book()?, qty).is_none();
    steps.iter().copied().find(|r| short && *r > a.rows)
}

/// Снимок не лучше того, что видно сейчас: новых кадров потока после запроса не было, либо монеты видимой части дают по потоку не
/// меньше, чем по снимку. Ошибок нет.
fn good(s: &QuoteSnapshot, seen: DateTime<Utc>, first: &OrderBook) -> bool {
    let visible = coins(first);
    first.received_at <= seen
        || s.book().is_some_and(|b| {
            let (now, then) = (walk(&first.bids, visible), walk(&b.bids, visible));
            now.0 <= then.0 && now.1 >= then.1
        })
}
