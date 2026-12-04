//! Файл: replay/raw_read.rs
//! Что делает: чтение сырого журнала бирж (storage/raw_log.rs:4-5: <data>/raw/<биржа>/<unix мс>.jsonl.zst, строка
//! {"t": мс получения, "c": соединение, "m": текст}) и слияние нескольких бирж в одну ленту по времени. Порядок
//! детерминирован: внутри файла строки стабильно сортируются по (t, номер строки), между биржами — по (t, биржа, номер
//! строки). Строки ответов узла ("k": "node_rpc") и строки без "m" пропускаются (не входы биржи). Файл, оборванный
//! на конце (пишется сейчас), читается до обрыва — число таких файлов в счётчике.
//! Кто вызывает: replay/raw_run.rs.
//! От чего зависит: zstd, serde_json.
//! Настройки: нет (только аргументы прогона: папка, биржи, окно времени).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Одна строка журнала биржи.
#[derive(Debug, Clone)]
pub struct RawLine {
    /// Время получения, unix мс (поле t).
    pub t: i64,
    /// Биржа (имя папки).
    pub venue: String,
    /// Номер строки у биржи по порядку файлов и строк (для устойчивого порядка).
    pub seq: u64,
    /// Соединение (поле c): канал WS или «rest <путь>».
    pub conn: String,
    /// Текст сообщения (поле m).
    pub msg: String,
}

/// Лента одной биржи: файлы по времени начала и строки текущего файла.
struct Stream {
    venue: String,
    files: VecDeque<PathBuf>,
    buf: VecDeque<RawLine>,
    seq: u64,
}

/// Слияние лент нескольких бирж.
pub struct Merged {
    streams: Vec<Stream>,
    from: Option<i64>,
    to: Option<i64>,
    /// Файлы, оборванные на конце (чтение до обрыва).
    pub broken_files: Vec<String>,
}

/// Что делает: файлы журнала биржи по времени начала (имя файла — unix мс). Принимает: папку биржи.
/// Возвращает: пути по возрастанию. Ошибки: папку не прочитать.
fn files_of(dir: &Path) -> Result<Vec<(i64, PathBuf)>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = vec![];
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if let Some(ms) = name
            .strip_suffix(".jsonl.zst")
            .and_then(|s| s.parse::<i64>().ok())
        {
            out.push((ms, p));
        }
    }
    out.sort();
    Ok(out)
}

impl Merged {
    /// Что делает: открывает журналы бирж. Принимает: папку raw, биржи (имена папок), окно [from, to] мс (None — без
    /// границы). Возвращает: ленту. Ошибки: папки биржи нет.
    pub fn open(
        raw: &Path,
        venues: &[String],
        from: Option<i64>,
        to: Option<i64>,
    ) -> Result<Self, String> {
        let mut streams = vec![];
        let mut sorted = venues.to_vec();
        sorted.sort();
        for v in sorted {
            let files = files_of(&raw.join(&v))?;
            // Файл, начатый после конца окна, не нужен; начатый до начала окна — может содержать строки окна.
            let files = files
                .into_iter()
                .filter(|(ms, _)| to.is_none_or(|t| *ms <= t))
                .map(|(_, p)| p)
                .collect();
            streams.push(Stream {
                venue: v,
                files,
                buf: VecDeque::new(),
                seq: 0,
            });
        }
        Ok(Merged {
            streams,
            from,
            to,
            broken_files: vec![],
        })
    }

    /// Что делает: следующая строка ленты (наименьшее (t, биржа, номер)). Возвращает: строку или None — конец.
    /// Ошибок нет: неразборчивая строка пропускается.
    pub fn next_line(&mut self) -> Option<RawLine> {
        for i in 0..self.streams.len() {
            self.fill(i);
        }
        let best = self
            .streams
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.buf.front().map(|l| (l.t, s.venue.clone(), l.seq, i)))
            .min()?;
        self.streams[best.3].buf.pop_front()
    }

    /// Что делает: дочитывает следующий файл биржи i, пока буфер пуст и файлы есть. Ошибок нет.
    fn fill(&mut self, i: usize) {
        while self.streams[i].buf.is_empty() {
            let Some(path) = self.streams[i].files.pop_front() else {
                return;
            };
            let venue = self.streams[i].venue.clone();
            let (lines, broken) = read_file(&path, &venue, &mut self.streams[i].seq);
            if broken {
                self.broken_files.push(path.display().to_string());
            }
            let (from, to) = (self.from, self.to);
            let mut kept: Vec<RawLine> = lines
                .into_iter()
                .filter(|l| from.is_none_or(|f| l.t >= f) && to.is_none_or(|t| l.t <= t))
                .collect();
            kept.sort_by_key(|l| (l.t, l.seq));
            self.streams[i].buf = kept.into();
        }
    }
}

/// Что делает: читает один файл zstd. Принимает: путь, биржу, счётчик строк биржи. Возвращает: строки и признак
/// обрыва (ошибка распаковки или чтения на середине). Ошибок нет.
fn read_file(path: &Path, venue: &str, seq: &mut u64) -> (Vec<RawLine>, bool) {
    let Ok(f) = std::fs::File::open(path) else {
        return (vec![], true);
    };
    let Ok(dec) = zstd::stream::read::Decoder::new(f) else {
        return (vec![], true);
    };
    let mut out = vec![];
    for line in BufReader::new(dec).lines() {
        let Ok(line) = line else { return (out, true) };
        *seq += 1;
        if let Some(l) = parse_line(&line, venue, *seq) {
            out.push(l);
        }
    }
    (out, false)
}

/// Что делает: разбор строки {"t","c","m"}. Принимает: текст, биржу, номер. Возвращает: строку или None — не
/// сообщение биржи (ответ узла "k", нет t/c/m). Ошибок нет.
pub fn parse_line(text: &str, venue: &str, seq: u64) -> Option<RawLine> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("k").is_some() {
        return None;
    }
    Some(RawLine {
        t: v.get("t")?.as_i64()?,
        venue: venue.to_string(),
        seq,
        conn: v.get("c")?.as_str()?.to_string(),
        msg: v.get("m")?.as_str()?.to_string(),
    })
}
