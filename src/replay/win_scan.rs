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

use std::borrow::Cow;
use std::collections::HashSet;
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

/// Лёгкий разбор строки (только нужные поля). Строки — заём из строки файла (Cow: без выделения памяти, если в
/// значении нет экранирования; 14.12.2026 — меньше выделений в горячем цикле).
#[derive(Deserialize)]
struct Env<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    v: Option<Cow<'a, str>>,
    #[serde(borrow)]
    s: Option<Cow<'a, str>>,
    ns: Option<i64>,
}

/// Строки файла окна в ОДИН переиспользуемый буфер (горячий цикл без новой строки на каждую строку файла; до
/// 14.12.2026 — BufRead::lines). Те же строки, что BufRead::lines: конец «\n» или «\r\n» снимается; как
/// storage/episode_files.rs read — на первой ошибке чтения (и не UTF-8) конец.
pub struct Lines {
    r: BufReader<zstd::Decoder<'static, BufReader<File>>>,
    buf: String,
    done: bool,
    /// Сколько строк отдано (позиция для контрольной точки внутри окна).
    pub n: u64,
}

impl Lines {
    /// Что делает: открыть файл окна. Ошибки: нет файла, сжатие повреждено в начале (как episode_files::read).
    pub fn open(path: &Path) -> std::io::Result<Lines> {
        let dec = zstd::Decoder::new(File::open(path)?)?;
        Ok(Lines {
            r: BufReader::new(dec),
            buf: String::new(),
            done: false,
            n: 0,
        })
    }

    /// Следующая строка (заём буфера до следующего вызова); None — конец файла или ошибка. Ошибок нет.
    pub fn next_line(&mut self) -> Option<&str> {
        if self.done {
            return None;
        }
        self.buf.clear();
        match self.r.read_line(&mut self.buf) {
            Ok(0) | Err(_) => {
                self.done = true;
                None
            }
            Ok(_) => {
                if self.buf.ends_with('\n') {
                    self.buf.pop();
                    if self.buf.ends_with('\r') {
                        self.buf.pop();
                    }
                }
                self.n += 1;
                Some(&self.buf)
            }
        }
    }
}

impl Lines {
    /// Что делает: пропустить строки до позиции n (без разбора). Ошибок нет (файл короче — конец).
    pub fn skip_to(&mut self, n: u64) {
        while self.n < n && self.next_line().is_some() {}
    }
}

/// Что делает: проход (см. шапку). Принимает: путь файла окна. Возвращает: Scan. Ошибки: как Lines::open.
pub fn scan(path: &Path) -> std::io::Result<Scan> {
    let mut pts = vec![];
    // Последнее время кадра по бирже: бирж в окне единицы — список, поиск по &str без новой строки на кадр.
    let mut last: Vec<(VenueId, i64)> = vec![];
    let mut unsorted = HashSet::new();
    let mut frame = |v: &str, ns: i64| match last.iter_mut().find(|(k, _)| k.0 == v) {
        Some((k, p)) => {
            if *p > ns {
                unsorted.insert(k.clone());
            }
            *p = ns;
        }
        None => last.push((VenueId(v.into()), ns)),
    };
    let mut rd = Lines::open(path)?;
    let mut i = 0usize;
    while let Some(l) = rd.next_line() {
        let row = i;
        i += 1;
        match serde_json::from_str::<Env>(l) {
            Ok(e) if e.kind == "f" => {
                if let (Some(v), Some(s), Some(ns)) = (&e.v, &e.s, e.ns)
                    && matches!(s.as_ref(), "Book" | "Diff" | "Snapshot")
                {
                    frame(v, ns);
                }
            }
            Ok(e) if e.kind == "dex" => pts.extend(point(row, l)),
            Ok(_) => {}
            Err(_) => {
                if let Some(f) = super::tap_fast::parse(l) {
                    if f.stream != TapStream::Trades {
                        frame(&f.venue.0, f.recv_ns);
                    }
                    continue;
                }
                pts.extend(point(row, l));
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
