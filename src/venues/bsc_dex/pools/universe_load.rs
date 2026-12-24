//! Файл: venues/bsc_dex/pools/universe_load.rs
//! Что делает: решение 640-б — сводка нагрузки вселенной в журнал, раз в минуту, без запросов к узлу и только при включённом курсе с шагом
//! (rate_held.rs rule): кругов графа и самый долгий, наибольшее отставание графа, слотов и память книги глубины, замен курса и свопов по
//! пулам курса, переподписок пачек и чтений узла от только что уснувших: их события, принятые до смены подписок, будят пул
//! (session.rs on_log → admit.rs wake), и каждое — чтение. По ней видно, помог ли шаг и не мал ли он.
//! Кто вызывает: pools/universe_pools.rs (run), graph_publish.rs (round), depth_review.rs (resubscribed, slept), session.rs (woken).
//! От чего зависит: pools/{listen, depth_book, depth_label, rate_held}.rs, storage/journal.rs. Настройки: через rate_held.rs.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::listen::Pools;
use super::rate_held;

/// Вид записи журнала.
pub const KIND: &str = "dex.universe_load";
/// Период сводки; столько же пул считается «только что уснувшим».
const EVERY: Duration = Duration::from_secs(60);

/// Счётчики с прошлой сводки.
#[derive(Default)]
pub struct Load {
    rounds: AtomicU64,
    longest_us: AtomicU64,
    lag_ms: AtomicU64,
    subs: AtomicU64,
    /// Уснувшие по пересмотру глубины и когда.
    slept: Mutex<HashMap<PoolRef, Instant>>,
    reads: AtomicU64,
}

impl Load {
    /// Круг графа: длительность (мс) и отставание при публикации (мс). Ошибок нет.
    pub fn round(&self, ms: f64, lag_ms: u64) {
        self.rounds.fetch_add(1, Ordering::Relaxed);
        self.longest_us.fetch_max((ms * 1000.0) as u64, Ordering::Relaxed);
        self.lag_ms.fetch_max(lag_ms, Ordering::Relaxed);
    }

    /// Пачка сменила подписки по пересмотру глубины. Ошибок нет.
    pub fn resubscribed(&self) {
        self.subs.fetch_add(1, Ordering::Relaxed);
    }

    /// Пул уснул по пересмотру глубины. Ошибок нет.
    pub fn slept(&self, r: &PoolRef) {
        self.slept.lock().unwrap_or_else(|p| p.into_inner()).insert(r.clone(), Instant::now());
    }

    /// Событие будит спящий пул — его читают с узла: считается, если пул уснул только что. У рынка таких нет. Ошибок нет.
    pub fn woken(&self, r: &PoolRef) {
        let slept = self.slept.lock().unwrap_or_else(|p| p.into_inner());
        if slept.get(r).is_some_and(|at| at.elapsed() < EVERY) {
            self.reads.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Чтений от только что уснувших с прошлой сводки (тесты). Ошибок нет.
    pub fn reads(&self) -> u64 {
        self.reads.load(Ordering::Relaxed)
    }

    /// Забыть уснувших давно. Ошибок нет.
    fn forget(&self) {
        self.slept.lock().unwrap_or_else(|p| p.into_inner()).retain(|_, at| at.elapsed() < EVERY);
    }

    /// Переподписок с прошлой сводки (тесты). Ошибок нет.
    pub fn subs(&self) -> u64 {
        self.subs.load(Ordering::Relaxed)
    }
}

/// Сводка раз в минуту до отмены задачи. Принимает: Pools вселенной. Ошибок нет.
pub async fn run(p: Pools) {
    let book = p.reg.depth();
    let mut was = (book.held().moves(), book.rate_swaps());
    loop {
        tokio::time::sleep(EVERY).await;
        book.held().load().forget();
        if rate_held::rule(&p.ctx).is_none() {
            continue;
        }
        let now = (book.held().moves(), book.rate_swaps());
        let (moves, swaps) = (now.0.saturating_sub(was.0), now.1.saturating_sub(was.1));
        was = now;
        let load = book.held().load();
        let take = |x: &AtomicU64| x.swap(0, Ordering::Relaxed);
        let (rounds, longest, lag, subs) = (take(&load.rounds), take(&load.longest_us) / 1000, take(&load.lag_ms), take(&load.subs));
        let reads = take(&load.reads);
        let (slots, _, bytes) = book.memory();
        let text = format!(
            "Вселенная DEX ↔ DEX за минуту: кругов графа {rounds}, самый долгий {longest} мс, наибольшее отставание {lag} мс; книга глубины \
             {slots} пулов, ≈ {} МБ; курс встречных сменился {moves} раз, свопов по пулам курса {swaps}; переподписок пачек {subs}, чтений узла от только что \
             уснувших пулов {reads}",
            bytes / 1_048_576
        );
        let data = json!({
            "rounds": rounds, "longest_ms": longest, "lag_ms": lag, "slots": slots, "bytes": bytes, "moves": moves, "swaps": swaps, "resubscribed": subs, "reads_after_sleep": reads,
        });
        p.ctx.log(Level::Info, KIND, text, Some(data)).await;
    }
}
