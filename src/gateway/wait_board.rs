//! Файл: gateway/wait_board.rs
//! Что делает: решение 582 (часть E) — доска очередей ожидания площадок для сторожа расчётов (core/calc_pulse.rs).
//! Ядро не знает адаптеров; адаптер DEX при создании (venues/bsc_dex/node/board_reg.rs, BscDex::new) записывает сюда
//! свою очередь узла под id площадки: снимок (ждущие и старейшее ожидание по классам срочности, пробуждений и выдач с
//! запуска) и пинок (звонок всем ждущим — места не выдаются, И7). Повторная запись того же id заменяет прежнюю (Н8:
//! пересоздание площадки не копит старые очереди).
//! Кто вызывает: venues/bsc_dex/node/board_reg.rs (put), venues/bsc_dex/node/queue_report.rs (QueueSnap),
//! core/calc_pulse.rs (snapshots, ring_all).
//! От чего зависит: gateway/urgency.rs (порядок классов в описании), std (Mutex, LazyLock).
//! Настройки: нет.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex};

/// Снимок очереди узла. Классы — по порядку срочности (gateway/urgency.rs): Trade, Check, Quote, Background, Verify.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueSnap {
    /// Ждущих по классам.
    pub waiting: [usize; 5],
    /// Сколько ждёт старейший ждущий класса, мс (0 — никто не ждёт).
    pub oldest_ms: [u64; 5],
    /// Пробуждений ждущих с запуска.
    pub wakes: u64,
    /// Выдано мест с запуска.
    pub grants: u64,
}

/// Имена классов для текста сторожа — по порядку QueueSnap.
pub const CLASS_NAMES: [&str; 5] = ["Trade", "Check", "Quote", "Background", "Verify"];

impl QueueSnap {
    /// Старейший ждущий ниже Trade: (номер класса, мс). None — ниже Trade никто не ждёт. Ошибок нет.
    pub fn oldest_below_trade(&self) -> Option<(usize, u64)> {
        (1..5)
            .filter(|i| self.waiting[*i] > 0)
            .map(|i| (i, self.oldest_ms[i]))
            .max_by_key(|(_, ms)| *ms)
    }
}

/// Очередь ожидания площадки, видимая сторожу.
pub trait Board: Send + Sync {
    /// Снимок очереди. Ошибок нет.
    fn snapshot(&self) -> QueueSnap;
    /// Пинок: звонок всем ждущим (места не выдаются). Ошибок нет.
    fn kick(&self);
}

/// Записанные очереди: id площадки → очередь.
type Boards = BTreeMap<String, Arc<dyn Board>>;

static BOARDS: LazyLock<Mutex<Boards>> = LazyLock::new(Default::default);

/// Замок доски (отравленный — данные как есть). Ошибок нет.
fn lock() -> std::sync::MutexGuard<'static, Boards> {
    BOARDS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Записать очередь площадки (повторная запись заменяет). Принимает: id площадки, очередь. Ошибок нет.
pub fn put(venue: &str, board: Arc<dyn Board>) {
    lock().insert(venue.to_string(), board);
}

/// Снимки всех очередей: (id площадки, снимок), по id. Ошибок нет.
pub fn snapshots() -> Vec<(String, QueueSnap)> {
    let boards: Vec<(String, Arc<dyn Board>)> =
        lock().iter().map(|(k, b)| (k.clone(), b.clone())).collect();
    boards.into_iter().map(|(k, b)| (k, b.snapshot())).collect()
}

/// Пинок всем очередям (И7). Ошибок нет.
pub fn ring_all() {
    let boards: Vec<Arc<dyn Board>> = lock().values().cloned().collect();
    for b in boards {
        b.kick();
    }
}
