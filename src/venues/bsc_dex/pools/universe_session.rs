//! Файл: venues/bsc_dex/pools/universe_session.rs
//! Что делает: суд С-8-4 (review-8 «Гипотезы релиза», Г1) — задачи сеанса слушателей вселенной (universe_live.rs) и
//! признак «служба вселенной работает»:
//! - Session держит ручки задач сеанса (проверки, голова и прогрев газа своего сеанса, читатель канала, отбор, новые
//!   пулы, пробуждение) и задачи пачек слушателей пулов (Sink.tasks — их заводит attach.rs) и при СБРОСЕ гасит все:
//!   штатный конец сеанса (смена связи с рынком) и отмена службы (universe.rs live.abort() сбрасывает будущее сеанса —
//!   его локальные значения, в т.ч. Session, сбрасываются). Сброс JoinHandle задачу не останавливает («the task
//!   continues running in the background» — https://docs.rs/tokio/latest/tokio/task/struct.JoinHandle.html), поэтому
//!   без Session задачи оставались сиротами, а повторный старт заводил второй комплект;
//! - Universe.running: true — с начала сеанса (start), false — при сбросе сеанса и остановке службы; готовность
//!   (universe_ready.rs) его требует: служба остановлена — циклы прежним путём; Universe.session — ручки отмены задач
//!   текущего сеанса (пусто — сеанса нет);
//! - stopped — остановка службы (universe.rs): снимок фонового графа вселенной снимается (bg.clear с причиной —
//!   graph_read::usable честно скажет «снимка нет»). Флаг started владельца графа не трогается: он общий по смыслу с
//!   рынком (parts.rs), повторный старт сеанса просит владельца пересобрать снимок (graph_owner::ensure);
//! - ended — решение 620 (К6): причина, по которой задача службы кончилась сама (текст паники).
//!
//! Кто вызывает: pools/universe_live.rs (Session), pools/universe.rs (stopped, ended).
//! От чего зависит: parts_universe.rs (Universe), pools/graph_snap.rs (clear).
//! Настройки: нет.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use tokio::task::{JoinError, JoinHandle};

use crate::gateway::errors::{ErrorCode, GatewayError};

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;

/// Задачи сеанса (см. шапку): гасятся при сбросе.
pub struct Session {
    u: Universe,
    tasks: Vec<JoinHandle<()>>,
    sink: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Session {
    /// Сеанс вселенной `u`; `sink` — задачи пачек слушателей (Sink.tasks). Ошибок нет.
    pub fn new(u: Universe, sink: Arc<Mutex<Vec<JoinHandle<()>>>>) -> Session {
        Session { u, tasks: Vec::new(), sink }
    }

    /// Добавить задачу сеанса. Ошибок нет.
    pub fn push(&mut self, t: JoinHandle<()>) {
        self.tasks.push(t);
    }

    /// Добавить задачи сеанса. Ошибок нет.
    pub fn extend(&mut self, t: Vec<JoinHandle<()>>) {
        self.tasks.extend(t);
    }

    /// Сеанс начат: свои ли голова и лента (own), служба работает (running), задачи сеанса — в Universe.session.
    /// Ошибок нет.
    pub fn start(&self, own: bool) {
        *self.u.session.lock().unwrap_or_else(|e| e.into_inner()) = self.tasks.iter().map(|t| t.abort_handle()).collect();
        self.u.own.store(own, Ordering::Release);
        self.u.running.store(true, Ordering::Release);
    }
}

impl Drop for Session {
    /// Конец сеанса или отмена службы: служба не работает, задачи сеанса и пачек погашены. Ошибок нет.
    fn drop(&mut self) {
        self.u.running.store(false, Ordering::Release);
        self.u.own.store(false, Ordering::Release);
        self.u.session.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for t in self.tasks.drain(..) {
            t.abort();
        }
        for t in self.sink.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            t.abort();
        }
    }
}

/// Остановка службы вселенной (universe.rs): не работает, снимок фонового графа вселенной снят с причиной `why`. Ошибок
/// нет.
pub fn stopped(u: &Universe, why: &str) {
    u.running.store(false, Ordering::Release);
    u.own.store(false, Ordering::Release);
    u.reg.graph_cache().bg().clear(Some(why.to_string()));
}

/// Причина «задача службы `what` кончилась сама» (К6): текст паники, если она была. Ошибок нет.
pub fn ended(ctx: &Ctx, what: &str, r: Result<(), JoinError>) -> GatewayError {
    let why = match r.map_err(JoinError::try_into_panic) {
        Ok(()) => "вышел без причины".to_string(),
        Err(Err(e)) => e.to_string(),
        Err(Ok(p)) => {
            let text = p.downcast_ref::<String>().cloned();
            format!("паника: {}", text.or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default())
        }
    };
    ctx.err(ErrorCode::Internal, format!("{what} кончился сам ({why}) — новый круг через dex.verify_retry_s"))
}
