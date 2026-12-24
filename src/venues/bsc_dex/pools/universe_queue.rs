//! Файл: venues/bsc_dex/pools/universe_queue.rs
//! Что делает: решение 616 (616-3 критики) — память службы вселенной о старых пулах, не оценённых предотбором (база —
//! universe_unrated.rs):
//! - какие уже стоят в очереди предотбора (канал найденного или ожидание курса в памяти сеанса) — второй раз не ставятся;
//! - при каких курсах база перечитана: повторно — только на новый запуск службы, смену якоря или когда курс получил ещё
//!   один хаб. Пересборка подписки на рынок базу не перечитывает (ожидающие переходят в новый сеанс — universe_live.rs);
//! - сигнал «проход волн окончен» (курсы хабов известны).
//!
//! Кто вызывает: pools/{universe, universe_import, universe_live, universe_unrated, universe_first_pick}.rs; tests/universe_old_616.rs.
//! От чего зависит: ctx.rs, parts_universe.rs, quote/bases_liquid.rs (list), pools/universe_store.rs (UniPool).
//! Настройки: нет своих (якорь — dex.settlement_contract, хабы — bases_liquid.rs).

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard};

use alloy_primitives::Address;
use tokio::sync::{Notify, mpsc};

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::super::quote::bases_liquid;
use super::universe_live::Found;
use super::universe_store::{SRC_IMPORT, UniPool};

/// Якорь и хабы с курсом, при которых база перечитана.
pub type Stamp = Vec<Address>;

/// Очередь неоценённых (поле Universe.unrated). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Queue {
    inner: Arc<Mutex<Inner>>,
    pass: Arc<Notify>,
}

#[derive(Default)]
struct Inner {
    /// Хеши ключей пулов в очереди (≈ 9 байт на пул).
    keys: HashSet<u64>,
    read: Option<Stamp>,
    /// Решение 635: найденное хотя бы одним проходом волн этой службы подключено; то же — для этого сеанса.
    filled: bool,
    ready: bool,
}

/// Хеш ключа пула. Ошибок нет.
fn id(p: &UniPool) -> u64 {
    let mut h = DefaultHasher::new();
    p.key().hash(&mut h);
    h.finish()
}

/// Хеши старых пулов списка (прочие источники в базе «не оценённых» не бывают). Ошибок нет.
pub fn ids(list: &[UniPool]) -> Vec<u64> {
    list.iter().filter(|p| p.source == SRC_IMPORT).map(id).collect()
}

/// Якорь и хабы сети, у которых сейчас есть курс, по порядку адресов. None — якоря нет. Ошибок нет.
pub fn stamp(ctx: &Ctx, u: &Universe) -> Option<Stamp> {
    let anchor = u.tokens.pin_anchor(ctx).usdt(ctx).ok()?;
    let mut s = bases_liquid::list(ctx, anchor);
    s.retain(|t| *t == anchor || u.prices.get(t).is_some());
    s.sort();
    Some(s)
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Ставит старые пулы в очередь. Возвращает: тех, кого в ней ещё не было. Ошибок нет.
    pub fn enter(&self, mut list: Vec<UniPool>) -> Vec<UniPool> {
        let mut g = self.lock();
        list.retain(|p| g.keys.insert(id(p)));
        list
    }

    /// Кусок `was` (ids) прошёл предотбор: в очереди остаются только `kept` — ждут курса в памяти сеанса. Ошибок нет.
    pub fn leave(&self, was: &[u64], kept: &[UniPool]) {
        let mut g = self.lock();
        was.iter().for_each(|k| {
            g.keys.remove(k);
        });
        g.keys.extend(ids(kept));
    }

    /// Проход волн окончен. Ошибок нет.
    pub fn passed(&self) {
        self.pass.notify_one();
    }

    /// Новый сеанс слушателей: его пулы ещё не подключены (решение 635). Ошибок нет.
    pub fn session(&self) {
        self.lock().ready = false;
    }

    /// Сеанс подключил пулы, прошедшие предотбор раньше; найденное волнами подключал прежний сеанс этой службы — больше
    /// ждать нечего. Ошибок нет.
    pub fn restored(&self) {
        let mut g = self.lock();
        g.ready |= g.filled;
    }

    /// Найденное проходом волн прошло предотбор и подключено (пустой кусок разобран — universe_live.rs). Ошибок нет.
    pub fn filled(&self) {
        let mut g = self.lock();
        (g.filled, g.ready) = (true, true);
    }

    /// Найденное первым проходом волн службы подключено к этому сеансу (universe_first_pick.rs). Ошибок нет.
    pub fn ready(&self) -> bool {
        self.lock().ready
    }

    /// Ждёт конца прохода волн, после которого базу пора перечитать. Возвращает: её будущую отметку. Ошибок нет.
    pub async fn due(&self, ctx: &Ctx, u: &Universe) -> Stamp {
        loop {
            self.pass.notified().await;
            if let Some(s) = stamp(ctx, u).filter(|s| self.lock().read.as_ref() != Some(s)) {
                return s;
            }
        }
    }

    /// База перечитана целиком при отметке `s`. Ошибок нет.
    pub fn read(&self, s: Stamp) {
        self.lock().read = Some(s);
    }

    /// Служба остановлена: память сеанса потеряна — следующий запуск перечитает базу; в очереди остаётся только то, что
    /// лежит в канале найденного. Ошибок нет.
    pub async fn reset(&self, rx: &Found, tx: &mpsc::Sender<Vec<UniPool>>) {
        let mut inbox = rx.lock().await;
        let mut held = Vec::new();
        while let Ok(list) = inbox.try_recv() {
            held.push(list);
        }
        *self.lock() = Inner { keys: held.iter().flat_map(|l| ids(l)).collect(), ..Default::default() };
        held.into_iter().for_each(|l| {
            let _ = tx.try_send(l);
        });
    }
}
