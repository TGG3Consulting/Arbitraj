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

use crate::core::types::{Asset, OrderBook, PriceLevel, TapView, VenueId};
use crate::core::window_at::{BookAt, Decode, books_before, ns_time};
use crate::core::window_book::Book;
use crate::gateway::tap::{TapData, TapStream};

/// Кадр биржи: поток, время получения (нс), содержимое.
pub(super) struct Frame {
    pub(super) stream: TapStream,
    pub(super) recv_ns: i64,
    pub(super) data: TapData,
}

/// Состояние разбора одной биржи (как window_at::Venue) и позиция в её кадрах.
#[derive(Default)]
pub(super) struct State {
    diff: Book,
    diff_ns: i64,
    snap: Option<(Vec<PriceLevel>, Vec<PriceLevel>, i64)>,
    book_frames: u64,
    diff_frames: u64,
    bad: u64,
    dropped: Option<String>,
    /// Сколько кадров биржи уже применено; момент последнего запроса.
    next: usize,
    last_ns: Option<i64>,
}

/// Кадры одной биржи и состояние.
struct Lane {
    frames: Vec<Frame>,
    /// Время кадров в файле не убывает — шаг вперёд точен.
    sorted: bool,
    st: State,
}

/// Инкрементальный стакан окна (см. шапку).
pub struct Walk<'a> {
    rows: &'a [String],
    asset: Asset,
    decode: Decode<'a>,
    lanes: HashMap<VenueId, Lane>,
}

impl<'a> Walk<'a> {
    /// Что делает: один разбор строк окна. Принимает: строки файла окна, монету, разбор кадра. Ошибок нет.
    pub fn new(rows: &'a [String], asset: &Asset, decode: Decode<'a>) -> Walk<'a> {
        let mut lanes: HashMap<VenueId, Lane> = HashMap::new();
        for r in rows {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(r) else {
                continue;
            };
            let Some(f) = crate::core::window_tap::parse(&v) else {
                continue;
            };
            if f.stream == TapStream::Trades {
                continue;
            }
            let lane = lanes.entry(f.venue).or_insert_with(|| Lane {
                frames: vec![],
                sorted: true,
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
        Walk {
            rows,
            asset: asset.clone(),
            decode,
            lanes,
        }
    }

    /// Что делает: стакан биржи на момент `before_ns` — то же, что books_before(rows, [v], asset, before_ns, decode)[v].
    /// Принимает: биржу, момент (Unix нс, кадры строго раньше). Возвращает: стакан или причину. Ошибок нет.
    pub fn at(&mut self, v: &VenueId, before_ns: i64) -> Result<BookAt, String> {
        let Some(lane) = self.lanes.get_mut(v) else {
            // Кадров биржи нет — состояние пустое, как у books_before.
            return pick(v, &self.asset, &State::default());
        };
        if !lane.sorted {
            let mut got = books_before(
                self.rows,
                std::slice::from_ref(v),
                &self.asset,
                before_ns,
                self.decode,
            );
            return got
                .remove(v)
                .unwrap_or_else(|| pick(v, &self.asset, &State::default()));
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

/// Один кадр — как тело цикла books_before. Ошибок нет (сбой разбора — счётчик).
pub(super) fn step(s: &mut State, v: &VenueId, f: &Frame, decode: Decode<'_>) {
    let d = match decode(v, f.stream, &f.data) {
        Ok(d) => d,
        Err(_) => {
            s.bad += 1;
            return;
        }
    };
    match (f.stream, d.view) {
        (TapStream::Book, TapView::Book { bids, asks }) => {
            s.book_frames += 1;
            s.snap = Some((bids, asks, f.recv_ns));
            s.dropped = None;
        }
        (TapStream::Book, TapView::Other(t)) => {
            if s.snap.take().is_some() {
                s.dropped = Some(format!("после снимка в потоке стакана пришло: {}", cut(&t)));
            }
        }
        (TapStream::Diff | TapStream::Snapshot, view @ TapView::Diff { .. }) => {
            s.diff_frames += 1;
            s.diff.apply(&view, 0);
            s.diff_ns = f.recv_ns;
        }
        _ => {}
    }
}

/// Выбор полного стакана — как window_at::pick, без поглощения состояния. Ошибки: текст — полного стакана нет.
pub(super) fn pick(v: &VenueId, asset: &Asset, s: &State) -> Result<BookAt, String> {
    let make = |bids, asks, ns, full_depth| BookAt {
        book: OrderBook {
            venue: v.clone(),
            asset: asset.clone(),
            bids,
            asks,
            exchange_time: None,
            received_at: ns_time(ns),
        },
        full_depth,
        recv_ns: ns,
    };
    if let Some((bids, asks, ns)) = &s.snap {
        return Ok(make(bids.clone(), asks.clone(), *ns, false));
    }
    if let Some((bids, asks)) = s.diff.levels() {
        return Ok(make(bids, asks, s.diff_ns, true));
    }
    let mut why = format!(
        "{}: полного стакана до момента решения нет (снимков торгового потока {}, кадров изменений {} — полного по \
         изменениям нет или разрыв версий",
        v.0, s.book_frames, s.diff_frames
    );
    if s.bad > 0 {
        why.push_str(&format!(", не разобрано кадров {}", s.bad));
    }
    if let Some(d) = &s.dropped {
        why.push_str(&format!("; {d}"));
    }
    why.push(')');
    Err(why)
}

/// Начало текста для причины (не больше 80 символов), как window_at::cut. Ошибок нет.
fn cut(t: &str) -> String {
    t.chars().take(80).collect()
}
