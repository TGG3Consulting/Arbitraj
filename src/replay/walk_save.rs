//! Файл: replay/walk_save.rs
//! Что делает: сохранение и восстановление потокового прохода окна (win_walk.rs Stream) для контрольной точки ВНУТРИ
//! окна (15.12.2026): позиция в файле (номер строки), по каждой бирже — ждущие кадры, номер следующего запроса,
//! состояние стакана (снимок торгового потока, счётчики, стакан изменений через тень book_shadow.rs). Кэш стакана не
//! сохраняется (пересчитывается — тот же стакан). Восстановление: файл открывается заново, строки до позиции
//! пропускаются без разбора. None при сохранении — состояние биржи не снять точно (тень) — точка не пишется.
//! Кто вызывает: replay/win_ck.rs.
//! От чего зависит: replay/{win_walk,book_state,book_shadow,win_scan}.rs.
//! Настройки: нет.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, PriceLevel, VenueId};
use crate::core::window_at::Decode;
use crate::gateway::tap::{TapData, TapStream};

use super::book_shadow::{BookSave, restore};
use super::book_state::{Frame, State};
use super::win_walk::{Lane, Stream};

#[derive(Serialize, Deserialize)]
struct FrameSave {
    s: TapStream,
    ns: i64,
    t: Option<String>,
    h: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct LaneSave {
    v: VenueId,
    pending: Vec<FrameSave>,
    qi: usize,
    diff_ns: i64,
    snap: Option<(Vec<PriceLevel>, Vec<PriceLevel>, i64)>,
    book_frames: u64,
    diff_frames: u64,
    bad: u64,
    dropped: Option<String>,
    last_ns: Option<i64>,
    book: BookSave,
}

/// Сохранённый проход окна.
#[derive(Serialize, Deserialize)]
pub struct StreamSave {
    line: u64,
    lanes: Vec<LaneSave>,
}

impl Stream<'_> {
    /// Что делает: снять состояние прохода. Возвращает: None — стакан какой-то биржи не снять точно. Ошибок нет.
    pub fn save(&self) -> Option<StreamSave> {
        let mut lanes = vec![];
        let mut keys: Vec<&VenueId> = self.lanes.keys().collect();
        keys.sort_by(|a, b| a.0.cmp(&b.0));
        for v in keys {
            let l = &self.lanes[v];
            let st = &l.st;
            let pending = l
                .pending
                .iter()
                .map(|f| FrameSave {
                    s: f.stream,
                    ns: f.recv_ns,
                    t: match &f.data {
                        TapData::Text(t) => Some(t.clone()),
                        TapData::Binary(_) => None,
                    },
                    h: match &f.data {
                        TapData::Binary(b) => Some(b.clone()),
                        TapData::Text(_) => None,
                    },
                })
                .collect();
            lanes.push(LaneSave {
                v: v.clone(),
                pending,
                qi: l.qi,
                diff_ns: st.diff_ns,
                snap: st.snap.clone(),
                book_frames: st.book_frames,
                diff_frames: st.diff_frames,
                bad: st.bad,
                dropped: st.dropped.clone(),
                last_ns: st.last_ns,
                book: st.sh.save(&st.diff)?,
            });
        }
        Some(StreamSave {
            line: self.lines.n,
            lanes,
        })
    }
}

/// Что делает: проход с сохранённого места. Принимает: как Stream::open + сохранённое. Ошибки: файл не открылся;
/// сохранённое не про эти запросы (биржи) — InvalidData.
pub fn resume<'a>(
    path: &Path,
    asset: &Asset,
    decode: Decode<'a>,
    queries: &[(VenueId, i64)],
    s: &StreamSave,
) -> std::io::Result<Stream<'a>> {
    let mut st = Stream::open(path, asset, decode, queries)?;
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "контрольная точка окна");
    if s.lanes.len() != st.lanes.len() {
        return Err(bad());
    }
    let mut lanes: HashMap<VenueId, Lane> = HashMap::new();
    for ls in &s.lanes {
        let mut l = st.lanes.remove(&ls.v).ok_or_else(bad)?;
        let (diff, sh) = restore(&ls.book);
        l.st = State {
            diff,
            diff_ns: ls.diff_ns,
            snap: ls.snap.clone(),
            book_frames: ls.book_frames,
            diff_frames: ls.diff_frames,
            bad: ls.bad,
            dropped: ls.dropped.clone(),
            next: 0,
            last_ns: ls.last_ns,
            sh,
        };
        l.qi = ls.qi;
        l.cache = None;
        l.pending = ls
            .pending
            .iter()
            .map(|f| Frame {
                stream: f.s,
                recv_ns: f.ns,
                data: match (&f.t, &f.h) {
                    (Some(t), _) => TapData::Text(t.clone()),
                    (_, h) => TapData::Binary(h.clone().unwrap_or_default()),
                },
            })
            .collect::<VecDeque<_>>();
        lanes.insert(ls.v.clone(), l);
    }
    st.lanes = lanes;
    st.lines.skip_to(s.line);
    Ok(st)
}
