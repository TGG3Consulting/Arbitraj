//! Файл: replay/gov.rs
//! Что делает: адаптивные ресурсы прогона cycle_replay — сколько потоков могут работать сейчас.
//! - Память: RSS процесса — VmRSS из /proc/self/status (Linux; читается не чаще раза в 200 мс). При RSS выше
//!   --mem-limit работать продолжает ОДИН поток (не ноль — прогон не встаёт), остальные ждут, пока RSS не упадёт ниже
//!   85 % лимита (гистерезис, чтобы не дёргаться). Падения по памяти нет: рост останавливается, работа идёт.
//! - CPU: раз в 2 с — загрузка всей машины по /proc/stat; потоков можно max(1, ядер − --cpu-reserve − занято чужими),
//!   где «занято чужими» = занятые ядра машины − наши активные потоки. Нет /proc — ограничение только --threads.
//!   Числа 200 мс, 2 с, 85 % — частота замеров и гистерезис замера, не торговые параметры.
//!   Поток берёт слот (admit) перед каждой задачей и отпускает после неё (Slot уничтожен).
//!
//! Кто вызывает: replay/sched.rs, replay/progress.rs (rss, active).
//! От чего зависит: std.
//! Настройки: нет (флаги --threads, --mem-limit, --cpu-reserve — src/bin/cycle_replay.rs).

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Время последнего замера памяти и CPU, прошлый замер CPU (занято, всего).
type Marks = (Instant, Instant, Option<(u64, u64)>);

/// Ограничитель (см. шапку).
pub struct Gov {
    max: usize,
    limit: Option<u64>,
    reserve: usize,
    active: AtomicUsize,
    pressed: AtomicBool,
    rss: AtomicU64,
    cpu_allow: AtomicUsize,
    /// Сколько раз поток ждал из-за памяти или CPU (для отчёта и теста).
    pub waits: AtomicU64,
    last: Mutex<Marks>,
    m: Mutex<()>,
    cv: Condvar,
}

/// Слот работы; уничтожен — слот свободен.
pub struct Slot<'a>(&'a Gov);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
        self.0.cv.notify_all();
    }
}

/// Что делает: RSS процесса, байт (VmRSS). Ошибок нет (не Linux — None).
pub fn rss_now() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let l = s.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = l.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// Занятое и полное время CPU машины (первая строка /proc/stat). Ошибок нет.
fn cpu_now() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let v: Vec<u64> = s
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    let total: u64 = v.iter().sum();
    let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

impl Gov {
    /// Что делает: ограничитель. Принимает: потоков всего, лимит памяти (байт), запас ядер. Ошибок нет.
    pub fn new(max: usize, limit: Option<u64>, reserve: usize) -> Gov {
        let t = Instant::now();
        Gov {
            max: max.max(1),
            limit,
            reserve,
            active: AtomicUsize::new(0),
            pressed: AtomicBool::new(false),
            rss: AtomicU64::new(rss_now().unwrap_or(0)),
            cpu_allow: AtomicUsize::new(max.max(1)),
            waits: AtomicU64::new(0),
            last: Mutex::new((t, t, cpu_now())),
            m: Mutex::new(()),
            cv: Condvar::new(),
        }
    }

    /// Активных потоков сейчас. Ошибок нет.
    pub fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    /// Последний замер RSS, байт. Ошибок нет.
    pub fn rss(&self) -> u64 {
        self.rss.load(Ordering::Relaxed)
    }

    /// Сейчас ли упёрлись в память. Ошибок нет.
    pub fn pressed(&self) -> bool {
        self.pressed.load(Ordering::Relaxed)
    }

    /// Обновить замеры (не чаще 200 мс / 2 с). Ошибок нет.
    fn sample(&self) {
        let mut g = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if now.duration_since(g.0) >= Duration::from_millis(200) {
            g.0 = now;
            if let Some(r) = rss_now() {
                self.rss.store(r, Ordering::Relaxed);
            }
            if let Some(l) = self.limit {
                let r = self.rss();
                if r > l {
                    self.pressed.store(true, Ordering::Relaxed);
                } else if r < l / 100 * 85 {
                    self.pressed.store(false, Ordering::Relaxed);
                }
            }
        }
        if now.duration_since(g.1) >= Duration::from_secs(2) {
            g.1 = now;
            if let (Some((b0, t0)), Some((b1, t1))) = (g.2, cpu_now()) {
                let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
                let busy = if t1 > t0 && b1 >= b0 {
                    (b1 - b0) as f64 / (t1 - t0) as f64 * cores as f64
                } else {
                    0.0
                };
                let others = (busy.round() as usize).saturating_sub(self.active());
                let free = cores.saturating_sub(self.reserve).saturating_sub(others);
                self.cpu_allow
                    .store(free.clamp(1, self.max), Ordering::Relaxed);
                g.2 = Some((b1, t1));
            }
        }
    }

    /// Сколько потоков можно сейчас. Ошибок нет.
    pub fn allowed(&self) -> usize {
        if self.pressed() {
            1
        } else {
            self.cpu_allow.load(Ordering::Relaxed).clamp(1, self.max)
        }
    }

    /// Что делает: взять слот работы — ждёт, пока активных меньше допустимого (минимум один всегда проходит).
    /// Возвращает: Slot. Ошибок нет.
    pub fn admit(&self) -> Slot<'_> {
        let mut waited = false;
        let mut g = self.m.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            self.sample();
            let a = self.active();
            if a < self.allowed() {
                self.active.fetch_add(1, Ordering::SeqCst);
                return Slot(self);
            }
            if !waited {
                waited = true;
                self.waits.fetch_add(1, Ordering::Relaxed);
            }
            g = self
                .cv
                .wait_timeout(g, Duration::from_millis(200))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}
