//! Файл: venues/bsc_dex/pools/rate_cell.rs
//! Что делает: решение 640-б — ячейка таблицы удержанных курсов (rate_held.rs Table) у книги глубины вселенной: таблица сейчас, замена
//! целиком, отметка «всё заново», конец срока недостоверного пула, сигнал пачкам «граф пересчитан на новом курсе».
//! Пишет только владелец графа (rate_turn.rs); слушатель, отбор мелких и проверки читают.
//! Кто вызывает: как rate_held.rs. От чего зависит: pools/{rate_held, graph_changes}.rs, tokio (watch). Настройки: нет.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use tokio::sync::watch;

use crate::core::types::PoolRef;

use super::graph_changes::Changes;
use super::rate_held::Table;
use super::universe_load::Load;
use super::universe_risen::Risen;

thread_local! {
    /// Таблица расчёта, который должен идти на одной таблице от начала до конца (pinned).
    static PIN: RefCell<Option<Arc<Table>>> = const { RefCell::new(None) };
}

/// Ячейка таблицы у книги глубины. Дешёво клонируется.
#[derive(Clone)]
pub struct Held(Arc<Inner>);

struct Inner {
    table: RwLock<Arc<Table>>,
    /// Комиссия, от которой зависит курс, сменилась: все записи — заново.
    stale: AtomicBool,
    /// Когда кончится ближайший срок недостоверного пула и чей он.
    due: Mutex<Option<(Instant, PoolRef)>>,
    /// Номер последней таблицы, по которой пересчитан граф, — сигнал пересмотру пачек (depth_review.rs).
    moved: watch::Sender<u64>,
    /// Замены записей с начала работы (одна замена — одна переоценка зависимых).
    moves: AtomicU64,
    load: Load,
    /// Решение 669: спящие пулы, у которых изменились деньги.
    risen: Risen,
    /// Очередь пересмотра: пачки идут по одной (depth_review.rs).
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Default for Held {
    fn default() -> Held {
        Held(Arc::new(Inner {
            table: Default::default(),
            stale: Default::default(),
            due: Default::default(),
            moved: watch::channel(0).0,
            moves: Default::default(),
            load: Default::default(),
            risen: Default::default(),
            turn: Default::default(),
        }))
    }
}

impl Held {
    /// Таблица сейчас (внутри pinned — закреплённая). Ошибок нет.
    pub fn table(&self) -> Arc<Table> {
        let pin = PIN.with(|p| p.borrow().clone());
        pin.unwrap_or_else(|| self.0.table.read().unwrap_or_else(|p| p.into_inner()).clone())
    }

    /// Замена таблицы (rate_turn.rs). `alive` проверяется под замком записи: брошенная работа не пишет. `moves` — сколько записей
    /// сменилось. Возвращает: записана ли. Ошибок нет.
    pub(super) fn put(&self, t: Arc<Table>, due: Option<(Instant, PoolRef)>, moves: u64, alive: &dyn Fn() -> bool) -> bool {
        let mut cell = self.0.table.write().unwrap_or_else(|p| p.into_inner());
        if !alive() {
            return false;
        }
        *cell = t;
        *self.0.due.lock().unwrap_or_else(|p| p.into_inner()) = due;
        self.0.moves.fetch_add(moves, Ordering::AcqRel);
        true
    }

    /// Все записи — заново на следующем круге (смена dex.v2_fee_pct: свопы и по удержанным копиям другие). Ошибок нет.
    pub fn invalidate(&self) {
        self.0.stale.store(true, Ordering::Release);
    }

    /// Забрать отметку «всё заново». Ошибок нет.
    pub(super) fn take_stale(&self) -> bool {
        self.0.stale.swap(false, Ordering::AcqRel)
    }

    /// Сон владельца графа до `other` или до конца срока недостоверного пула (нет ни того, ни другого — вечно). Срок вышел — пул помечен
    /// изменённым в `changes`: круг пойдёт, даже если других изменений нет. Ошибок нет.
    pub(super) async fn sleep(&self, other: Option<tokio::time::Instant>, changes: &Changes) {
        let due = self.0.due.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|d| tokio::time::Instant::from_std(d.0));
        match [other, due].into_iter().flatten().min() {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
        self.lapse(changes);
    }

    /// Срок вышел — пометить пул (см. sleep). Ошибок нет.
    fn lapse(&self, changes: &Changes) {
        let mut due = self.0.due.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, r)) = due.take_if(|d| d.0 <= Instant::now()) {
            changes.mark(&r);
        }
    }

    /// Ближайший срок недостоверного пула (тесты). Ошибок нет.
    pub fn due(&self) -> Option<Instant> {
        self.0.due.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|d| d.0)
    }

    /// Замен записей с начала работы. Ошибок нет.
    pub fn moves(&self) -> u64 {
        self.0.moves.load(Ordering::Acquire)
    }

    /// Граф на этой таблице опубликован: курс менялся — пачкам пора пересмотреть свои пулы. Ошибок нет.
    pub fn announce(&self) {
        let n = self.moves();
        self.0.moved.send_if_modified(|m| std::mem::replace(m, n) != n);
    }

    /// Нагрузка вселенной за минуту (universe_load.rs). Ошибок нет.
    pub fn load(&self) -> &Load {
        &self.0.load
    }

    /// Спящие пулы к перечитыванию (universe_risen.rs). Ошибок нет.
    pub fn risen(&self) -> &Risen {
        &self.0.risen
    }

    /// Подписка на announce. Ошибок нет.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.0.moved.subscribe()
    }

    /// Очередь пересмотра пачек. Ошибок нет.
    pub(super) fn turn(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.0.turn.clone()
    }
}

/// Расчёт `f` на одной таблице `t`, что бы ни записал владелец тем временем (отбор мелких: отпечаток и расчёт). Синхронный. Ошибок нет.
pub fn pinned<T>(t: Option<&Arc<Table>>, f: impl FnOnce() -> T) -> T {
    struct Back(Option<Arc<Table>>);
    impl Drop for Back {
        fn drop(&mut self) {
            PIN.with(|p| *p.borrow_mut() = self.0.take());
        }
    }
    let Some(t) = t else { return f() };
    let _back = Back(PIN.with(|p| p.borrow_mut().replace(t.clone())));
    f()
}
