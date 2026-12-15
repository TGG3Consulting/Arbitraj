//! Файл: replay/book_walk.rs
//! Что делает: стакан биржи окна на момент точки — ИНКРЕМЕНТАЛЬНО, тот же результат, что core/window_at.rs
//! books_before (решения 218, 221), но без разбора всех кадров окна заново на каждую точку. Кадры окна разбираются
//! один раз (строка → кадр, window_tap::parse), по каждой бирже — свой список кадров по порядку файла (без Trades,
//! как books_before). Состояние биржи (последний снимок торгового потока, стакан по изменениям window_book.rs,
//! счётчики причины) двигается вперёд до момента очередного запроса; выбор полного стакана — та же логика, что
//! window_at::pick (повторена здесь пошагово: в window_at состояние закрытое, код бота не меняется).
//! Точность: books_before берёт кадры биржи с временем строго раньше момента в порядке файла. Это ровно префикс
//! списка кадров биржи, если время кадров биржи в файле не убывает — тогда шаг вперёд даёт тот же стакан. Если у
//! биржи время в файле где-то убывает — для неё каждый запрос идёт через сам books_before (результат тот же, быстрее
//! нет). Запрос на момент раньше предыдущего — разбор биржи начинается сначала.
//! Кто вызывает: replay/feed_window.rs, replay/win_walk.rs (State, step, pick — потоковый разбор), тесты.
//! От чего зависит: core/window_at.rs (books_before, BookAt, ns_time, Decode), core/window_book.rs, core/window_tap.rs.
//! Настройки: нет.

use std::collections::HashMap;

use crate::core::types::{Asset, VenueId};
use crate::core::window_at::{BookAt, Decode};
use crate::gateway::tap::TapStream;

pub(super) use super::book_state::{Frame, State, pick, step};

/// Кадры одной биржи и состояние.
struct Lane {
    frames: Vec<Frame>,
    /// Время кадров в файле не убывает — шаг вперёд точен; иначе — book_unsorted.rs.
    sorted: bool,
    order: Option<super::book_unsorted::Order>,
    st: State,
}

/// Инкрементальный стакан окна (см. шапку).
pub struct Walk<'a> {
    asset: Asset,
    decode: Decode<'a>,
    lanes: HashMap<VenueId, Lane>,
}

impl<'a> Walk<'a> {
    /// Что делает: один разбор строк окна. Принимает: строки файла окна, монету, разбор кадра. Ошибок нет.
    pub fn new(rows: &[String], asset: &Asset, decode: Decode<'a>) -> Walk<'a> {
        let mut w = Walk::start(asset, decode);
        for r in rows {
            w.push(r);
        }
        w.finish();
        w
    }

    /// Что делает: пустой проход (строки — push, затем finish; без хранения строк файла). Ошибок нет.
    pub fn start(asset: &Asset, decode: Decode<'a>) -> Walk<'a> {
        Walk {
            asset: asset.clone(),
            decode,
            lanes: HashMap::new(),
        }
    }

    /// Что делает: одна строка файла окна (кадр биржи — в её список, остальное — пропуск). Ошибок нет.
    pub fn push(&mut self, r: &str) {
        let Some(f) = super::tap_fast::parse(r) else {
            return;
        };
        if f.stream == TapStream::Trades {
            return;
        }
        let lane = self.lanes.entry(f.venue).or_insert_with(|| Lane {
            frames: vec![],
            sorted: true,
            order: None,
            st: State::default(),
        });
        if lane.frames.last().is_some_and(|p| p.recv_ns > f.recv_ns) {
            lane.sorted = false;
        }
        lane.frames.push(Frame {
            stream: f.stream,
            recv_ns: f.recv_ns,
            data: f.data,
        });
    }

    /// Что делает: пересборок с нуля у бирж с обратным временем (book_unsorted.rs). Ошибок нет.
    pub fn rebuilds(&self) -> u64 {
        self.lanes
            .values()
            .filter_map(|l| l.order.as_ref())
            .map(|o| o.rebuilds)
            .sum()
    }

    /// Что делает: строки кончились — порядок по времени для бирж с убывающим временем. Ошибок нет.
    pub fn finish(&mut self) {
        for l in self.lanes.values_mut().filter(|l| !l.sorted) {
            l.order = Some(super::book_unsorted::Order::new(&l.frames));
        }
    }

    /// Что делает: стакан биржи на момент `before_ns` — то же, что books_before(rows, [v], asset, before_ns, decode)[v].
    /// Принимает: биржу, момент (Unix нс, кадры строго раньше). Возвращает: стакан или причину. Ошибок нет.
    pub fn at(&mut self, v: &VenueId, before_ns: i64) -> Result<BookAt, String> {
        let Some(lane) = self.lanes.get_mut(v) else {
            // Кадров биржи нет — состояние пустое, как у books_before.
            return pick(v, &self.asset, &State::default());
        };
        if let Some(o) = &mut lane.order {
            o.advance(&lane.frames, &mut lane.st, v, before_ns, self.decode);
            return pick(v, &self.asset, &lane.st);
        }
        if lane.st.last_ns.is_some_and(|l| before_ns < l) {
            lane.st = State::default();
        }
        lane.st.last_ns = Some(before_ns);
        while let Some(f) = lane.frames.get(lane.st.next) {
            if f.recv_ns >= before_ns {
                break;
            }
            lane.st.next += 1;
            step(&mut lane.st, v, f, self.decode);
        }
        pick(v, &self.asset, &lane.st)
    }
}
