//! Файл: venues/bsc_dex/place_state.rs (модуль resubscribe::place::place_state)
//! Что делает: решение 579, этап 1 (проект nocex/design.md §1, §5) — хранение Площадки DEX: состояние автомата
//! (place.rs State), канал ядра последнего attach, задачи П (голова, чаевые, книги; кошельки — Subs.wallet_tasks),
//! запущенные книги одной сети (Started П); зеркало режима AtomicU8 — чтение без замка (Р3-Н3, этап 2).
//! Владелец записи — place_tasks.rs / place_pools.rs под Subs.change; std-замок через await не держится.
//! Этап 2: `Mirror` — зеркало режима в Parts.place (его читают путь циклов, заёмщик, исполнитель, сверка исхода и
//! вселенная — cycle_parts.rs, без замка change, Р3-Н3); пишет его только `after` (place_tasks.rs) и передача П → Р
//! (отметка «передача» на время рыночной подписки — Н2 критики реализации этапа 1).
//! Кто вызывает: place.rs, place_tasks.rs, place_pools.rs, тесты (snapshot, task_ids).
//! От чего зависит: place.rs (State, Mode), resubscribe.rs (Started).
//! Настройки: нет.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::gateway::events::MarketEvent;

use super::{Mode, State};

/// Задачи и канал Площадки в П.
#[derive(Default)]
pub(in crate::venues::bsc_dex::resubscribe) struct Run {
    pub(in crate::venues::bsc_dex::resubscribe) state: State,
    /// Канал событий ядра из последнего attach.
    pub(in crate::venues::bsc_dex::resubscribe) out: Option<mpsc::Sender<MarketEvent>>,
    /// Голова, чаевые, книги П (кошельки — Subs.wallet_tasks).
    pub(in crate::venues::bsc_dex::resubscribe) tasks: Vec<JoinHandle<()>>,
    /// Запущенные книги одной сети П (очистка — по ним, как у stop).
    pub(in crate::venues::bsc_dex::resubscribe) started: super::super::Started,
}

/// Площадка: состояние под Subs.change и зеркало режима. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Place {
    pub(in crate::venues::bsc_dex::resubscribe) run: Arc<Mutex<Run>>,
    mode: Arc<AtomicU8>,
}

impl Place {
    /// Что делает: режим без замка (зеркало). Ошибок нет.
    pub fn mode(&self) -> Mode {
        match self.mode.load(Ordering::Acquire) {
            1 => Mode::Wait,
            2 => Mode::P,
            3 => Mode::R,
            _ => Mode::No,
        }
    }

    /// Что делает: режим Площадки (рынка нет) — для этапа 2 (Р3, Р4, исполнитель). Ошибок нет.
    pub fn is_p(&self) -> bool {
        self.mode() == Mode::P
    }

    /// Что делает: состояние автомата и число задач П (голова, чаевые, книги; кошельки — отдельно). Ошибок нет.
    pub fn snapshot(&self) -> (State, usize) {
        let r = self.run.lock().unwrap_or_else(|x| x.into_inner());
        (r.state, r.tasks.len())
    }

    /// Что делает: id задач П по порядку запуска — отличить «ничего не сделано» от перезапуска (тесты). Ошибок нет.
    pub fn task_ids(&self) -> Vec<tokio::task::Id> {
        let r = self.run.lock().unwrap_or_else(|x| x.into_inner());
        r.tasks.iter().map(|t| t.id()).collect()
    }

    /// Что делает: обновляет зеркало по состоянию. Ошибок нет.
    pub(in crate::venues::bsc_dex::resubscribe) fn mirror(&self, s: &State) {
        self.mode.store(s.mode as u8, Ordering::Release);
    }
}

impl super::super::Subs {
    /// Что делает: Площадка этой подписки (режим, состояние — экраны и этап 2, тесты). Ошибок нет.
    pub fn place(&self) -> super::Place {
        self.place.clone()
    }
}

/// Отметка зеркала «идёт передача П → Р» (не режим автомата).
const HAND: u8 = 4;

/// Зеркало режима Площадки для Parts (см. шапку): значение — AtomicU8 (чтение без замка), смена — в watch (вселенная
/// пересматривает ожидание рынка, pools/universe_live.rs). Дешёво клонируется.
#[derive(Clone)]
pub struct Mirror(Arc<AtomicU8>, Arc<tokio::sync::watch::Sender<()>>);

impl Default for Mirror {
    fn default() -> Self {
        Mirror(
            Default::default(),
            Arc::new(tokio::sync::watch::channel(()).0),
        )
    }
}

impl Mirror {
    /// Что делает: ставит режим автомата и будит подписчиков смены. Ошибок нет.
    pub fn set(&self, m: Mode) {
        self.store(m as u8);
    }

    /// Что делает: отметка «передача П → Р» (до итога подписки). Ошибок нет.
    pub fn hand(&self) {
        self.store(HAND);
    }

    fn store(&self, v: u8) {
        if self.0.swap(v, Ordering::AcqRel) != v {
            self.1.send_replace(());
        }
    }

    /// Что делает: подписка на смену режима. Ошибок нет.
    pub fn watch(&self) -> tokio::sync::watch::Receiver<()> {
        self.1.subscribe()
    }

    /// Что делает: режим Площадки (рынка нет). Ошибок нет.
    pub fn is_p(&self) -> bool {
        self.0.load(Ordering::Acquire) == Mode::P as u8
    }

    /// Что делает: идёт передача П → Р — задачи П сняты, рыночные ещё не подняты. Ошибок нет.
    pub fn handing(&self) -> bool {
        self.0.load(Ordering::Acquire) == HAND
    }
}
