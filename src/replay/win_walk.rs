//! Файл: replay/win_walk.rs
//! Что делает: стакан биржи окна на момент точки — ПОТОКОВО (второй проход файла, без загрузки окна в память), тот
//! же результат, что book_walk.rs Walk::at и core/window_at.rs books_before. Условие: у каждой запрашиваемой биржи
//! время кадров в файле не убывает (проверено win_scan.rs; иначе окно идёт старым путём feed_window.rs).
//! Почему точно: books_before берёт кадры биржи с временем строго раньше момента в порядке файла; при неубывающем
//! времени это префикс кадров биржи. Здесь кадры биржи применяются (book_walk.rs step) строго в порядке файла:
//! кадр, пришедший раньше следующего запроса биржи, применяется сразу (если очередь биржи пуста); иначе ждёт в
//! очереди биржи. Запросы биржи идут по возрастанию времени (точки — по времени), поэтому очередь держит только кадры
//! от текущего момента до места чтения файла — память не растёт с размером окна. Кадры бирж без запросов и кадры
//! позже последнего запроса биржи не нужны (никогда не войдут в префикс) — не хранятся.
//! Зависимость между точками окна: ТОЛЬКО через стакан (состояние кадров до момента точки); расчёт точки (eval.rs)
//! от других точек не зависит. Поэтому проход стакана — последовательный, а расчёт точек делится на части.
//! Память (14.12.2026): строки файла — в один буфер (win_scan.rs Lines), лёгкий разбор — заём строки (Cow), стакан
//! точки — общий Arc, пока состояние биржи не изменилось (at_shared: кэш сбрасывается на каждом кадре).
//! Кто вызывает: replay/win_job.rs, тесты (tests/replay_scale_walk.rs).
//! От чего зависит: replay/book_walk.rs (State, step, pick, Frame), replay/win_scan.rs (Lines), replay/win_feed.rs.
//! Настройки: нет.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;

use crate::core::types::{Asset, OrderBook, VenueId};
use crate::core::window_at::{BookAt, Decode};

use super::book_walk::{Frame, State, pick, step};
use super::win_scan::Lines;

/// Стакан на момент, общий для точек с одним состоянием биржи.
type Shared = Result<Arc<OrderBook>, String>;

/// Биржа: очередь кадров, состояние, её моменты запросов (по возрастанию), номер следующего, стакан текущего
/// состояния (None — состояние менялось после последнего выбора).
pub(super) struct Lane {
    pub(super) pending: VecDeque<Frame>,
    pub(super) st: State,
    pub(super) queries: Vec<i64>,
    pub(super) qi: usize,
    pub(super) cache: Option<Shared>,
}

impl Lane {
    /// Момент следующего запроса; None — запросов больше нет.
    pub(super) fn next_q(&self) -> Option<i64> {
        self.queries.get(self.qi).copied()
    }

    /// Применить кадр (book_walk.rs step) и сбросить стакан текущего состояния.
    pub(super) fn apply(&mut self, v: &VenueId, f: &Frame, decode: Decode<'_>) {
        step(&mut self.st, v, f, decode);
        self.cache = None;
    }
}

/// Потоковый стакан окна (см. шапку).
pub struct Stream<'a> {
    pub(super) lines: Lines,
    pub(super) asset: Asset,
    pub(super) decode: Decode<'a>,
    pub(super) lanes: HashMap<VenueId, Lane>,
}

impl<'a> Stream<'a> {
    /// Что делает: открыть файл окна. Принимает: путь, монету, разбор кадра, запросы — (биржа, момент нс) В ТОМ
    /// ПОРЯДКЕ, в котором будет вызываться at (по возрастанию времени). Ошибки: файл не открывается.
    pub fn open(
        path: &Path,
        asset: &Asset,
        decode: Decode<'a>,
        queries: &[(VenueId, i64)],
    ) -> std::io::Result<Stream<'a>> {
        let mut lanes: HashMap<VenueId, Lane> = HashMap::new();
        for (v, ns) in queries {
            let l = lanes.entry(v.clone()).or_insert_with(|| Lane {
                pending: VecDeque::new(),
                st: State::default(),
                queries: vec![],
                qi: 0,
                cache: None,
            });
            l.queries.push(*ns);
        }
        Ok(Stream {
            lines: Lines::open(path)?,
            asset: asset.clone(),
            decode,
            lanes,
        })
    }

    /// Что делает: стакан биржи на момент — следующий запрос из списка open. Принимает: биржу, момент (нс, кадры
    /// строго раньше). Возвращает: стакан или причину (как books_before). Ошибок нет.
    pub fn at(&mut self, v: &VenueId, ns: i64) -> Result<BookAt, String> {
        self.advance(v, ns);
        let r = match self.lanes.get(v) {
            Some(l) => pick(v, &self.asset, &l.st),
            None => pick(v, &self.asset, &State::default()),
        };
        self.after(v);
        r
    }

    /// Что делает: то же, что at, но стакан — общий Arc: пока кадров биржи не было, следующие точки получают ту же
    /// копию (без копирования уровней). Принимает/ошибки: как at.
    pub fn at_shared(&mut self, v: &VenueId, ns: i64) -> Shared {
        self.advance(v, ns);
        let asset = &self.asset;
        let mk = |st: &State| pick(v, asset, st).map(|b| Arc::new(b.book));
        let r = match self.lanes.get_mut(v) {
            Some(l) => l.cache.get_or_insert_with(|| mk(&l.st)).clone(),
            None => mk(&State::default()),
        };
        self.after(v);
        r
    }

    /// Довести состояние биржи до момента: кадры строго раньше ns применены, файл прочитан до первого кадра биржи
    /// не раньше ns (или до конца). Ошибок нет.
    fn advance(&mut self, v: &VenueId, ns: i64) {
        let decode = self.decode;
        loop {
            let Some(l) = self.lanes.get_mut(v) else {
                return;
            };
            while l.pending.front().is_some_and(|f| f.recv_ns < ns) {
                let f = l.pending.pop_front().expect("front есть");
                l.apply(v, &f, decode);
            }
            if !l.pending.is_empty() {
                return;
            }
            // Очередь пуста: читать файл, пока не придёт кадр этой биржи не раньше момента (или конец файла).
            let Some(line) = self.lines.next_line() else {
                return;
            };
            super::win_feed::feed(&mut self.lanes, decode, line, v, ns);
        }
    }

    /// После выбора стакана: запрос сделан; кадры очереди раньше следующего запроса — применить сразу (очередь
    /// остаётся короткой); запросов больше нет — очередь не нужна. Ошибок нет.
    fn after(&mut self, v: &VenueId) {
        let decode = self.decode;
        let Some(l) = self.lanes.get_mut(v) else {
            return;
        };
        l.qi += 1;
        let nq = l.next_q();
        while let (Some(f), Some(q)) = (l.pending.front(), nq) {
            if f.recv_ns >= q {
                break;
            }
            let f = l.pending.pop_front().expect("front есть");
            l.apply(v, &f, decode);
        }
        if nq.is_none() {
            l.pending.clear();
        }
    }
}
