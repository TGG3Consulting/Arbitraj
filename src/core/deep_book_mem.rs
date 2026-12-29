//! Файл: core/deep_book_mem.rs
//! Что делает: решение 751 — память самого полного стакана по (площадка, тикер площадки, валюта пары) и решение «брать снимок, спросить
//! биржу или остаться на обычном стакане» (look). Отдельно от памяти exec_book.rs: там снимок REST берётся раньше потока.
//! • Снимок годен не дольше venue.book_stale_ms от отправки запроса и пока видимая часть потока не хуже: те же монеты по строкам
//!   потока дают не меньше, чем по снимку. Хуже — рынок просел: снимок не берётся, новый запрос в этом же окне, не больше EXTRA.
//! • Окно запроса — venue.book_stale_ms, и когда «не хватило и в полном». Сбой держит длинное окно (exec_book_fail.rs window).
//! • Наш ордер (forget) снимает снимок и окно; номер поколения не даёт положить ответ, ушедший до ордера: в нём съеденные нами
//!   строки. Окно сбоя остаётся.
//! • Ступень Binance помнится по числу строк, которое понадобилось (step): с 1000 заново не начинаем.
//! • Нажатие человека обходит окна, кроме паузы после 429.
//! Кто вызывает: core/deep_book.rs; Inner.deep_books (inner.rs). От чего зависит: deep_book_rows.rs, ask.rs (снимок), core/types.
//! Настройки: своих нет — сроки передаёт deep_book.rs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{Cash, OwnBook, Side, VenueId};

use super::ask::View as Snap;
use super::deep_book_rows::{good, next, rows_for};

/// Сколько раз за окно негодный снимок берётся заново (суд Г5): одна продажа котирует трижды — вход, сравнение площадок, проверка под
/// ходом; сдвиг верха стакана между ними не должен возвращать её к обычному стакану. Устройство пути продажи, не порог.
const EXTRA: u8 = 2;

/// Ключ: (площадка, тикер площадки, валюта пары — решение 770).
pub(super) type Key = (VenueId, String, Cash);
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
    snap: Option<(Snap, Instant, DateTime<Utc>)>,
    /// Последний запрос: когда отправлен и сколько строк.
    sent: Option<(Instant, u32)>,
    /// Сколько лишних запросов этого окна (снимок стал негоден) уже было.
    extra: u8,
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
    pub first: OwnBook<'a>,
    pub qty: Decimal,
    /// Ступени биржи по возрастанию, не пусто (gateway/deep_book.rs).
    pub steps: &'static [u32],
    /// venue.book_stale_ms.
    pub stale: Duration,
    /// Окно после сбоя (не короче stale).
    pub fail: Duration,
    /// Не «Перегон»: котировка на каждый тик без срока — самая дорогая ступень не чаще окна fail.
    pub rare: bool,
    /// Нажал человек.
    pub manual: bool,
}

/// Решение look.
pub(super) enum Look {
    /// Взять этот снимок.
    Use(Snap),
    /// Остаться на обычном стакане; почему.
    Keep(String),
    /// Спросить биржу: номер поколения и сколько строк.
    Ask(u64, u32),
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
            // Дорогая ступень и монет всё равно мало — сдвиг верха ничего не меняет, лишнего запроса нет (О4).
            let short = s.own().and_then(|b| rows_for(b, w.qty)).is_none();
            let spent = self.extra >= EXTRA || (short && self.dear(w));
            if spent && !w.manual {
                return Look::Keep("стакан ушёл вниз быстрее, чем бот его читает".into());
            }
            self.extra += u8::from(!w.manual);
            self.snap = None;
            return self.ask(self.step(w.steps), now);
        }
        if let Some(why) = failed {
            return Look::Keep(why);
        }
        if let (Some((t, _)), false) = (self.sent, w.manual) {
            let window = if self.dear(w) { w.stale.max(w.fail) } else { w.stale };
            if now.duration_since(t) <= window {
                return Look::Keep(format!("прошлый запрос меньше {} мс назад", window.as_millis()));
            }
        }
        self.extra = 0;
        self.ask(self.step(w.steps), now)
    }

    /// Прошлый запрос — самая дорогая ступень вне «Перегона». Ошибок нет.
    fn dear(&self, w: &Want<'_>) -> bool {
        w.rare && w.steps.len() > 1 && w.steps.last() == self.sent.as_ref().map(|x| &x.1)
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
    pub(super) fn put(&mut self, epoch: u64, s: &Snap, at: Instant, first: OwnBook<'_>, qty: Decimal) -> bool {
        if epoch != self.epoch {
            return false;
        }
        self.fail = None;
        let all = s.asked().filter(|a| a.whole).and(s.own()).map_or(usize::MAX, |b| b.rows(Side::Sell).len());
        self.need = s.own().and_then(|b| rows_for(b, qty)).unwrap_or(all);
        self.snap = Some((s.clone(), at, first.at()));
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
        self.extra = 0;
    }
}
