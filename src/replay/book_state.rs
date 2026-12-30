//! Файл: replay/book_state.rs
//! Что делает: состояние стакана одной биржи окна (как window_at::Venue) и шаг по кадру — как тело цикла
//! core/window_at.rs books_before; выбор полного стакана — как window_at::pick. Вынесено из book_walk.rs 15.12.2026
//! (размер файла). Плюс «тень» стакана изменений (book_shadow.rs) — чтобы сохранить состояние в контрольную точку
//! внутри окна: core/window_book.rs Book закрытый, код бота не меняется.
//! Кто вызывает: replay/book_walk.rs, replay/book_unsorted.rs, replay/win_walk.rs, replay/walk_save.rs.
//! От чего зависит: core/window_book.rs, core/window_at.rs (BookAt, ns_time, Decode), replay/book_shadow.rs.
//! Настройки: нет.

use crate::core::types::{Asset, OrderBook, PriceLevel, TapView, VenueId};
use crate::core::window_at::{BookAt, Decode, ns_time};
use crate::core::window_book::Book;
use crate::gateway::tap::{TapData, TapStream};

use super::book_shadow::Shadow;

/// Кадр биржи: поток, время получения (нс), содержимое.
pub(super) struct Frame {
    pub(super) stream: TapStream,
    pub(super) recv_ns: i64,
    pub(super) data: TapData,
}

/// Состояние разбора одной биржи (как window_at::Venue) и позиция в её кадрах.
#[derive(Default)]
pub(super) struct State {
    pub(super) diff: Book,
    pub(super) diff_ns: i64,
    pub(super) snap: Option<(Vec<PriceLevel>, Vec<PriceLevel>, i64)>,
    pub(super) book_frames: u64,
    pub(super) diff_frames: u64,
    pub(super) bad: u64,
    pub(super) dropped: Option<String>,
    /// Сколько кадров биржи уже применено (book_walk.rs); момент последнего запроса.
    pub(super) next: usize,
    pub(super) last_ns: Option<i64>,
    /// Тень стакана изменений — для контрольной точки (book_shadow.rs).
    pub(super) sh: Shadow,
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
            s.sh.before(&view, &s.diff);
            let at = s.diff.apply(&view, 0);
            s.sh.after(view, at);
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
            cash: crate::core::types::Cash::Base,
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
