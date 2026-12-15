//! Файл: replay/win_src.rs
//! Что делает: источник стакана точки для второго прохода окна (win_ck.rs): потоковый (win_walk.rs Stream — время
//! кадров запрашиваемых бирж в файле не убывает) или точный запасной (book_walk.rs Walk — кадры окна разобраны одним
//! потоковым чтением файла, строки файла в памяти НЕ держатся; биржа с обратным временем — book_unsorted.rs). До
//! 15.12.2026 запасной путь шёл через feed_window.rs of_window: все строки файла + все моменты окна в памяти.
//! Почему запасной путь держит разобранные кадры биржи: books_before применяет кадры в ПОРЯДКЕ ФАЙЛА среди тех, что
//! раньше момента; при обратном ходе времени поздний в файле кадр с ранним временем меняет стакан всех следующих
//! моментов, а стакан изменений от порядка применения зависит — сортировка кадров по времени дала бы другой
//! результат. Снимок для контрольной точки — только у потокового (у запасного — None, окно с начала).
//! Кто вызывает: replay/win_ck.rs.
//! От чего зависит: replay/{win_walk,walk_save,book_walk,win_scan}.rs.
//! Настройки: нет.

use std::path::Path;
use std::sync::Arc;

use crate::core::types::{Asset, OrderBook, VenueId};
use crate::core::window_at::Decode;

use super::book_walk::Walk;
use super::walk_save::StreamSave;
use super::win_walk::Stream;

/// Источник стакана (см. шапку).
pub(super) enum Src<'a> {
    S(Stream<'a>),
    W(Walk<'a>),
}

impl<'a> Src<'a> {
    /// Что делает: запасной источник — одно потоковое чтение файла. Ошибки: файл не открылся.
    pub(super) fn exact(
        path: &Path,
        asset: &Asset,
        decode: Decode<'a>,
    ) -> std::io::Result<Src<'a>> {
        let mut lines = super::win_scan::Lines::open(path)?;
        let mut w = Walk::start(asset, decode);
        while let Some(l) = lines.next_line() {
            w.push(l);
        }
        w.finish();
        Ok(Src::W(w))
    }

    /// Что делает: стакан биржи на момент (кадры строго раньше). Ошибки: текст — полного стакана нет.
    pub(super) fn at(&mut self, v: &VenueId, ns: i64) -> Result<Arc<OrderBook>, String> {
        match self {
            Src::S(s) => s.at_shared(v, ns),
            Src::W(w) => w.at(v, ns).map(|b| Arc::new(b.book)),
        }
    }

    /// Что делает: снимок прохода (только потоковый). Ошибок нет.
    pub(super) fn save(&self) -> Option<StreamSave> {
        match self {
            Src::S(s) => s.save(),
            Src::W(_) => None,
        }
    }
}
