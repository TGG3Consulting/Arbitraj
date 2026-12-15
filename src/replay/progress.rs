//! Файл: replay/progress.rs
//! Что делает: прогресс прогона cycle_replay в stderr раз в 30 с. Строка: эпизоды и окна — готово по числу и по
//! объёму (сжатые байты файлов), строк, прошло, оценка конца по объёму (прошло × осталось байт / сделано байт; у окна в
//! работе сделанный объём = его байты × доля посчитанных точек), RSS процесса, активных и допустимых потоков, раз
//! ожидания ресурсов. Вторая строка — до 8 самых тяжёлых окон в работе: id, объём, точек посчитано/всего. Без сумм.
//! Период 30 с — частота строки на экране (не торговый параметр; задан задачей Тиграна).
//! Кто вызывает: replay/sched.rs, replay/run.rs.
//! От чего зависит: std (потоки, mpsc, атомики), replay/gov.rs.
//! Настройки: нет.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::Scope;
use std::time::{Duration, Instant};

use super::gov::Gov;

/// Пересборок стакана с нуля у бирж с обратным временем кадров (book_unsorted.rs) за прогон.
pub static REBUILDS: AtomicU64 = AtomicU64::new(0);

/// Период строки прогресса.
const EVERY: Duration = Duration::from_secs(30);

/// Окно в работе: id, байт, точек всего, посчитано.
struct Live {
    id: String,
    bytes: u64,
    points: usize,
    done: usize,
    t0: Instant,
}

/// Счётчики прогона.
pub struct Progress {
    eps: usize,
    wins: usize,
    bytes: u64,
    eps_done: AtomicUsize,
    wins_done: AtomicUsize,
    bytes_done: AtomicU64,
    rows: AtomicUsize,
    live: Mutex<BTreeMap<usize, Live>>,
    t0: Instant,
}

/// Пока жив — поток прогресса пишет строки; при уничтожении поток заканчивается.
pub struct Tick {
    _stop: Sender<()>,
}

impl Progress {
    /// Что делает: счётчики с нуля. Принимает: всего эпизодов, окон, байт. Ошибок нет.
    pub fn new(eps: usize, wins: usize, bytes: u64) -> Progress {
        Progress {
            eps,
            wins,
            bytes,
            eps_done: AtomicUsize::new(0),
            wins_done: AtomicUsize::new(0),
            bytes_done: AtomicU64::new(0),
            rows: AtomicUsize::new(0),
            live: Mutex::new(BTreeMap::new()),
            t0: Instant::now(),
        }
    }

    /// Что делает: окно взято в работу (номер источника, id, байт, точек). Ошибок нет.
    pub fn begin(&self, src: usize, id: &str, bytes: u64, points: usize) {
        let l = Live {
            id: id.into(),
            bytes,
            points,
            done: 0,
            t0: Instant::now(),
        };
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(src, l);
    }

    /// Что делает: посчитаны точки части (номер источника, точек, строк). Ошибок нет.
    pub fn part(&self, src: usize, points: usize, rows: usize) {
        self.rows.fetch_add(rows, Ordering::Relaxed);
        if let Some(l) = self
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&src)
        {
            l.done += points;
        }
    }

    /// Что делает: источник готов (эпизод — true), его байты. Ошибок нет.
    pub fn done(&self, src: usize, episode: bool, bytes: u64) {
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&src);
        let c = if episode {
            &self.eps_done
        } else {
            &self.wins_done
        };
        c.fetch_add(1, Ordering::Relaxed);
        self.bytes_done.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Что делает: строки прогресса. Принимает: ограничитель (RSS, потоки). Ошибок нет.
    pub fn line(&self, gov: &Gov) -> String {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let part: f64 = live
            .values()
            .map(|l| l.bytes as f64 * l.done as f64 / l.points.max(1) as f64)
            .sum();
        let done = self.bytes_done.load(Ordering::Relaxed) as f64 + part;
        let s = self.t0.elapsed().as_secs();
        let eta = if done > 0.0 {
            format!(
                "{} с",
                (s as f64 * (self.bytes as f64 - done).max(0.0) / done) as u64
            )
        } else {
            "—".into()
        };
        let mb = |b: f64| (b / 1_048_576.0) as u64;
        let mut heavy: Vec<&Live> = live.values().collect();
        heavy.sort_by_key(|l| std::cmp::Reverse(l.bytes));
        let list: Vec<String> = heavy
            .iter()
            .take(8)
            .map(|l| {
                // Остаток окна — по скорости его же точек с начала окна в этом прогоне.
                let el = l.t0.elapsed().as_secs_f64();
                let left = if l.done > 0 {
                    format!(
                        "≈{} с",
                        (el * (l.points - l.done.min(l.points)) as f64 / l.done as f64) as u64
                    )
                } else {
                    "—".into()
                };
                format!(
                    "{} {} МБ точек {}/{} осталось {left}",
                    l.id,
                    mb(l.bytes as f64),
                    l.done,
                    l.points
                )
            })
            .collect();
        format!(
            "прогресс: эпизодов {}/{}, окон {}/{}, объём {}/{} МБ, строк {}, прошло {s} с, осталось ≈{eta} (по объёму), \
             память {} МБ, потоков {} из {}, ожиданий ресурсов {}, пересборок стакана {}\n  в работе: {}",
            self.eps_done.load(Ordering::Relaxed),
            self.eps,
            self.wins_done.load(Ordering::Relaxed),
            self.wins,
            mb(done),
            mb(self.bytes as f64),
            self.rows.load(Ordering::Relaxed),
            mb(gov.rss() as f64),
            gov.active(),
            gov.allowed(),
            gov.waits.load(Ordering::Relaxed),
            REBUILDS.load(Ordering::Relaxed),
            if list.is_empty() {
                "—".into()
            } else {
                list.join("; ")
            }
        )
    }

    /// Что делает: поток прогресса в области потоков. Принимает: область, ограничитель. Возвращает: Tick (пока жив —
    /// строки раз в 30 с; уничтожен — поток выходит). Ошибок нет.
    pub fn start<'s, 'e: 's>(&'e self, sc: &'s Scope<'s, 'e>, gov: &'e Gov) -> Tick {
        let (tx, rx) = mpsc::channel::<()>();
        sc.spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(EVERY) {
                eprintln!("{}", self.line(gov));
            }
        });
        Tick { _stop: tx }
    }
}
