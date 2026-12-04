//! Файл: replay/progress.rs
//! Что делает: прогресс прогона cycle_replay в stderr раз в 30 с — эпизодов и окон обработано из всего, строк,
//! прошедшее время. Без сумм. Период 30 с — частота строки на экране (не торговый параметр; задан задачей Тиграна).
//! Кто вызывает: replay/run.rs.
//! От чего зависит: std (потоки, mpsc, атомики).
//! Настройки: нет.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::Scope;
use std::time::{Duration, Instant};

/// Период строки прогресса.
const EVERY: Duration = Duration::from_secs(30);

/// Счётчики прогона.
pub struct Progress {
    eps: usize,
    wins: usize,
    eps_done: AtomicUsize,
    wins_done: AtomicUsize,
    rows: AtomicUsize,
    t0: Instant,
}

/// Пока жив — поток прогресса пишет строки; при уничтожении поток заканчивается.
pub struct Tick {
    _stop: Sender<()>,
}

impl Progress {
    /// Что делает: счётчики с нуля. Принимает: всего эпизодов и окон. Ошибок нет.
    pub fn new(eps: usize, wins: usize) -> Progress {
        Progress {
            eps,
            wins,
            eps_done: AtomicUsize::new(0),
            wins_done: AtomicUsize::new(0),
            rows: AtomicUsize::new(0),
            t0: Instant::now(),
        }
    }

    /// Что делает: отметить готовый эпизод (true) или окно (false) и его строки. Ошибок нет.
    pub fn done(&self, episode: bool, rows: usize) {
        let c = if episode {
            &self.eps_done
        } else {
            &self.wins_done
        };
        c.fetch_add(1, Ordering::Relaxed);
        self.rows.fetch_add(rows, Ordering::Relaxed);
    }

    /// Что делает: строка прогресса. Ошибок нет.
    pub fn line(&self) -> String {
        format!(
            "прогресс: эпизодов {}/{}, окон {}/{}, строк {}, прошло {} с",
            self.eps_done.load(Ordering::Relaxed),
            self.eps,
            self.wins_done.load(Ordering::Relaxed),
            self.wins,
            self.rows.load(Ordering::Relaxed),
            self.t0.elapsed().as_secs()
        )
    }

    /// Что делает: поток прогресса в области потоков. Принимает: область. Возвращает: Tick (пока жив — строки раз в
    /// 30 с; уничтожен — поток выходит). Ошибок нет.
    pub fn start<'s, 'e: 's>(&'e self, sc: &'s Scope<'s, 'e>) -> Tick {
        let (tx, rx) = mpsc::channel::<()>();
        sc.spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(EVERY) {
                eprintln!("{}", self.line());
            }
        });
        Tick { _stop: tx }
    }
}
