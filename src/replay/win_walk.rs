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
//! Кто вызывает: replay/win_job.rs, тесты (tests/replay_scale_walk.rs).
//! От чего зависит: replay/book_walk.rs (State, step, pick, Frame), replay/win_scan.rs (lines), core/window_tap.rs.
//! Настройки: нет.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use serde::Deserialize;

use crate::core::types::{Asset, VenueId};
use crate::core::window_at::{BookAt, Decode};
use crate::gateway::tap::TapStream;

use super::book_walk::{Frame, State, pick, step};

/// Биржа: очередь кадров, состояние, её моменты запросов (по возрастанию) и номер следующего.
struct Lane {
    pending: VecDeque<Frame>,
    st: State,
    queries: Vec<i64>,
    qi: usize,
}

impl Lane {
    /// Момент следующего запроса; None — запросов больше нет.
    fn next_q(&self) -> Option<i64> {
        self.queries.get(self.qi).copied()
    }
}

/// Лёгкий разбор строки: тип и биржа (чтобы не разбирать целиком кадры бирж без запросов).
#[derive(Deserialize)]
struct Env {
    #[serde(rename = "type")]
    kind: String,
    v: Option<String>,
}

/// Потоковый стакан окна (см. шапку).
pub struct Stream<'a> {
    lines: Box<dyn Iterator<Item = String> + 'a>,
    asset: Asset,
    decode: Decode<'a>,
    lanes: HashMap<VenueId, Lane>,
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
            });
            l.queries.push(*ns);
        }
        Ok(Stream {
            lines: Box::new(super::win_scan::lines(path)?),
            asset: asset.clone(),
            decode,
            lanes,
        })
    }

    /// Что делает: стакан биржи на момент — следующий запрос из списка open. Принимает: биржу, момент (нс, кадры
    /// строго раньше). Возвращает: стакан или причину (как books_before). Ошибок нет.
    pub fn at(&mut self, v: &VenueId, ns: i64) -> Result<BookAt, String> {
        let decode = self.decode;
        loop {
            let Some(l) = self.lanes.get_mut(v) else {
                return pick(v, &self.asset, &State::default());
            };
            while l.pending.front().is_some_and(|f| f.recv_ns < ns) {
                let f = l.pending.pop_front().expect("front есть");
                step(&mut l.st, v, &f, decode);
            }
            if !l.pending.is_empty() {
                break;
            }
            // Очередь пуста: читать файл, пока не придёт кадр этой биржи не раньше момента (или конец файла).
            let Some(line) = self.lines.next() else { break };
            self.feed(&line, v, ns);
        }
        let asset = &self.asset;
        let Some(l) = self.lanes.get_mut(v) else {
            return pick(v, asset, &State::default());
        };
        let r = pick(v, asset, &l.st);
        l.qi += 1;
        // Кадры очереди раньше следующего запроса — применить сразу (очередь остаётся короткой).
        let nq = l.next_q();
        while let (Some(f), Some(q)) = (l.pending.front(), nq) {
            if f.recv_ns >= q {
                break;
            }
            let f = l.pending.pop_front().expect("front есть");
            step(&mut l.st, v, &f, decode);
        }
        if nq.is_none() {
            l.pending.clear();
        }
        r
    }

    /// Одна строка файла: кадр запрашиваемой биржи — применить или в очередь. Текущий запрос (биржа, момент) —
    /// для него кадр раньше момента применяется сразу. Ошибок нет.
    fn feed(&mut self, line: &str, cur: &VenueId, cur_ns: i64) {
        // Лёгкий разбор отсекает строки не-кадры и кадры бирж без запросов; не разобрался — полный разбор.
        if let Ok(e) = serde_json::from_str::<Env>(line) {
            let ours = e.v.is_some_and(|x| self.lanes.contains_key(&VenueId(x)));
            if e.kind != "f" || !ours {
                return;
            }
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        let Some(f) = crate::core::window_tap::parse(&val) else {
            return;
        };
        if f.stream == TapStream::Trades {
            return;
        }
        let Some(l) = self.lanes.get_mut(&f.venue) else {
            return;
        };
        let limit = if &f.venue == cur {
            Some(cur_ns)
        } else {
            l.next_q()
        };
        let Some(q) = limit else {
            return; // запросов биржи больше нет — кадр не нужен
        };
        let fr = Frame {
            stream: f.stream,
            recv_ns: f.recv_ns,
            data: f.data,
        };
        if l.pending.is_empty() && fr.recv_ns < q {
            step(&mut l.st, &f.venue, &fr, self.decode);
        } else {
            l.pending.push_back(fr);
        }
    }
}
