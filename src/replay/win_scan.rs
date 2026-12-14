//! Файл: replay/win_scan.rs
//! Что делает: первый ПОТОКОВЫЙ проход файла окна (без загрузки файла в память): точки DEX окна в сжатом виде (номер
//! строки, время, площадки, сторона, цена — всё, что нужно моменту, feed_window.rs) и проверка, что у каждой биржи
//! время кадров в файле не убывает (условие точности потокового стакана win_walk.rs, как book_walk.rs Lane::sorted).
//! Разбор точки — ровно как feed_window.rs of_window (serde_json::Value → DexPoint). Кадр для проверки порядка —
//! лёгкий разбор полей type/v/s/ns; строка, которую лёгкий разбор не взял, разбирается полностью (window_tap::parse).
//! Лёгкий разбор берёт НЕ МЕНЬШЕ кадров, чем window_tap::parse (без проверки t/h) — значит, «время убывает» может
//! сработать лишний раз (тогда окно идёт старым точным путём feed_window.rs), но не пропустить убывание.
//! Чтение — как storage/episode_files.rs read: строки до первой ошибки (незакрытый кадр zstd — конец).
//! Кто вызывает: replay/win_job.rs.
//! От чего зависит: core/window_dex.rs (DexPoint), core/window_tap.rs (parse), zstd.
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::Value;

use crate::core::types::{Side, VenueId};
use crate::core::window_dex::DexPoint;
use crate::gateway::tap::TapStream;

/// Точка DEX окна — только то, что нужно моменту.
pub struct Pt {
    /// Номер строки файла (id момента «win:<окно>:<номер>»).
    pub row: usize,
    pub at: DateTime<Utc>,
    pub buy_on: VenueId,
    pub sell_on: VenueId,
    pub venue: VenueId,
    pub side: Side,
    pub price: Decimal,
}

impl Pt {
    /// Биржа точки — сторона, противоположная DEX (как feed_window.rs). Ошибок нет.
    pub fn cex(&self) -> &VenueId {
        match self.side {
            Side::Sell => &self.buy_on,
            Side::Buy => &self.sell_on,
        }
    }
}

/// Итог прохода: точки по порядку строк, биржи с убывающим временем кадров, сжатых байт файла.
pub struct Scan {
    pub pts: Vec<Pt>,
    pub unsorted: HashSet<VenueId>,
}

/// Лёгкий разбор строки (только нужные поля).
#[derive(Deserialize)]
struct Env {
    #[serde(rename = "type")]
    kind: String,
    v: Option<String>,
    s: Option<String>,
    ns: Option<i64>,
}

/// Что делает: открыть файл окна для чтения строк. Принимает: путь. Возвращает: строки. Ошибки: как
/// episode_files::read (нет файла, сжатие повреждено в начале).
pub fn lines(path: &Path) -> std::io::Result<impl Iterator<Item = String> + use<>> {
    let dec = zstd::Decoder::new(File::open(path)?)?;
    // Как read: на первой ошибке строки — конец.
    Ok(BufReader::new(dec).lines().map_while(Result::ok))
}

/// Что делает: проход (см. шапку). Принимает: путь файла окна. Возвращает: Scan. Ошибки: как lines.
pub fn scan(path: &Path) -> std::io::Result<Scan> {
    let mut pts = vec![];
    let mut last: HashMap<VenueId, i64> = HashMap::new();
    let mut unsorted = HashSet::new();
    let mut frame = |v: VenueId, ns: i64| {
        if last.get(&v).is_some_and(|p| *p > ns) {
            unsorted.insert(v.clone());
        }
        last.insert(v, ns);
    };
    for (i, l) in lines(path)?.enumerate() {
        match serde_json::from_str::<Env>(&l) {
            Ok(e) if e.kind == "f" => {
                if let (Some(v), Some(s), Some(ns)) = (e.v, e.s, e.ns)
                    && matches!(s.as_str(), "Book" | "Diff" | "Snapshot")
                {
                    frame(VenueId(v), ns);
                }
            }
            Ok(e) if e.kind == "dex" => pts.extend(point(i, &l)),
            Ok(_) => {}
            Err(_) => {
                let Ok(v) = serde_json::from_str::<Value>(&l) else {
                    continue;
                };
                if let Some(f) = crate::core::window_tap::parse(&v) {
                    if f.stream != TapStream::Trades {
                        frame(f.venue, f.recv_ns);
                    }
                    continue;
                }
                pts.extend(point(i, &l));
            }
        }
    }
    Ok(Scan { pts, unsorted })
}

/// Точка из строки — как feed_window.rs of_window. Ошибок нет (не точка — None).
fn point(i: usize, l: &str) -> Option<Pt> {
    let v = serde_json::from_str::<Value>(l).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("dex") {
        return None;
    }
    let p: DexPoint = serde_json::from_value(v.get("point").cloned()?).ok()?;
    Some(Pt {
        row: i,
        at: p.at,
        buy_on: p.buy_on,
        sell_on: p.sell_on,
        venue: p.venue,
        side: p.side,
        price: p.price,
    })
}
