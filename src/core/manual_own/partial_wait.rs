//! Файл: core/manual_own/partial_wait.rs
//! Что делает: решение 588 — реестр частичных покупок, ждущих разбора другой сделки (partial.rs, решение 464), и ответ
//! человека такой сделке. Хозяин сделки, пока она ждёт, — задача исполнителя: кнопка сделку не трогает, а кладёт ответ
//! сюда; исполнитель забирает его (close), останавливает сделку (Halted) и освобождает монету; дальше ведёт команда кнопки
//! (partial_cmd.rs).
//! - На одно ожидание — один ответ: второму — отказ. Ответ хранится в записи, поэтому нажатие до начала сна и во время
//!   пересчёта не теряется; смена сделки, которую ждём (retarget), ответ сохраняет.
//! - Ответ принят — запись живёт до освобождения монеты (released из ride_guard.rs): команда ждёт его по своей ссылке.
//!   С экрана запись уходит сразу. Ответа нет — запись снимает close или Drop (задача оборвалась).
//! - Замок реестра решает гонку «кнопка — разбор другой сделки»: press первым — решение человека, close первым — «бот
//!   продолжил сделку».
//!
//! Память процесса: после перезапуска реестр пуст, сделка — «прервана перезапуском» с обычными кнопками.
//! Кто вызывает: partial.rs (open, retarget, pause, close), partial_cmd.rs (find, press, freed), ride_guard.rs (released),
//! partial_row.rs (rows), sale_price.rs (waits).
//! От чего зависит: coin_key.rs, deal.rs, manual.rs (publish), engine.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use tokio::sync::Notify;

use crate::core::coin_key::CoinKey;
use crate::core::deal::Deal;
use crate::core::engine::Core;

/// Решение человека по ждущей сделке.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// «Продать на бирже сейчас».
    Sell,
    /// «Беру на себя».
    Take,
}

/// Ответ человека: что решил и кто нажал.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    pub kind: Kind,
    pub who: String,
}

/// Место ждущей сделки: кого ждём, ответ, будильники.
pub struct Seat {
    coin: CoinKey,
    /// (сделка, разбора которой ждём; ответ человека). Меняется под замком реестра.
    state: Mutex<(String, Option<Press>)>,
    /// Будит ожидание исполнителя (разрешение хранится: нажатие до сна не теряется).
    bell: Notify,
    /// Монета освобождена задачей исполнителя (разрешение хранится).
    free: Notify,
}

static LIST: LazyLock<Mutex<HashMap<String, Arc<Seat>>>> = LazyLock::new(Default::default);
/// Сколько записей в реестре — чтобы конец каждой сделки не брал замок зря.
static LIVE: AtomicUsize = AtomicUsize::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Правка реестра под его замком (со счётчиком LIVE). Ошибок нет.
fn list<R>(f: impl FnOnce(&mut HashMap<String, Arc<Seat>>) -> R) -> R {
    let mut l = lock(&LIST);
    let r = f(&mut l);
    LIVE.store(l.len(), Ordering::Release);
    r
}

/// Ожидание исполнителя. Снимается close; оборвалось — Drop.
pub struct Waiting {
    core: Core,
    id: String,
    seat: Arc<Seat>,
}

/// Поставить сделку в реестр. Принимает: ядро, сделку, id сделки, разбора которой ждём. Возвращает: ожидание.
pub fn open(core: &Core, deal: &Deal, z: &str) -> Waiting {
    let seat = Arc::new(Seat {
        coin: CoinKey::of(&deal.direction.asset),
        state: Mutex::new((z.to_string(), None)),
        bell: Notify::new(),
        free: Notify::new(),
    });
    list(|l| l.insert(deal.id.clone(), seat.clone()));
    crate::core::manual::publish(core);
    Waiting { core: core.clone(), id: deal.id.clone(), seat }
}

impl Waiting {
    /// Сменилась сделка, разбора которой ждём: запись и ответ — те же. Ошибок нет.
    pub fn retarget(&self, z: &str) {
        let old = std::mem::replace(&mut lock(&self.seat.state).0, z.to_string());
        if old != z {
            crate::core::manual::publish(&self.core);
        }
    }

    /// Чьего разбора ждём. Ошибок нет.
    pub fn target(&self) -> String {
        lock(&self.seat.state).0.clone()
    }

    /// Ответ, если он уже есть. Ошибок нет.
    fn answer(&self) -> Option<Press> {
        lock(&self.seat.state).1.clone()
    }

    /// Конец ожидания (Drop — тот же): забрать ответ. Ответа нет — запись, если она ещё наша, снята под тем же замком,
    /// позднее нажатие получит отказ. Ошибок нет.
    pub fn close(&self) -> Option<Press> {
        list(|l| {
            let got = self.answer();
            if got.is_none() && l.get(&self.id).is_some_and(|s| Arc::ptr_eq(s, &self.seat)) {
                l.remove(&self.id);
            }
            got
        })
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.close();
        crate::core::manual::publish(&self.core);
    }
}

/// Сон исполнителя: до разбора другой сделки (wake) или ответа человека. Принимает: ожидание, будильник, созданный до
/// расчёта. Возвращает: ответ или None — проснулись без него. Ошибок нет.
pub async fn pause(w: &Waiting, wake: impl Future<Output = ()>) -> Option<Press> {
    if let Some(p) = w.answer() {
        return Some(p);
    }
    tokio::select! {
        _ = wake => {}
        _ = w.seat.bell.notified() => {}
    }
    w.answer()
}

/// Ждёт ли сделка решения сейчас (на экране): запись есть, ответа ещё нет. Возвращает: чьего разбора ждёт. Ошибок нет.
pub fn waits(id: &str) -> Option<String> {
    let l = lock(&LIST);
    let s = lock(&l.get(id)?.state);
    s.1.is_none().then(|| s.0.clone())
}

/// Ждущие сделки: (id, чьего разбора ждёт). Ошибок нет.
pub fn rows() -> Vec<(String, String)> {
    let l = lock(&LIST);
    let open = l.iter().filter_map(|(id, s)| {
        let s = lock(&s.state);
        s.1.is_none().then(|| (id.clone(), s.0.clone()))
    });
    open.collect()
}

/// Ответ человека. Принимает: ядро, id сделки, решение, кто. Возвращает: место сделки (ждать freed) и чьего разбора она
/// ждала. Ошибки: ожидания уже нет; решение уже принято другим нажатием.
pub fn press(core: &Core, id: &str, kind: Kind, who: &str) -> Result<(Arc<Seat>, String), String> {
    let got = list(|l| {
        let seat = l.get(id).ok_or("ожидание уже кончилось — бот продолжил сделку")?;
        let mut s = lock(&seat.state);
        if let Some(p) = &s.1 {
            return Err(format!("решение по сделке уже принято ({})", p.who));
        }
        s.1 = Some(Press { kind, who: who.to_string() });
        Ok((seat.clone(), s.0.clone()))
    })?;
    got.0.bell.notify_one();
    crate::core::manual::publish(core);
    Ok(got)
}

impl Seat {
    /// Дождаться, пока задача исполнителя остановит сделку и освободит монету. Ошибок нет.
    pub async fn freed(&self) {
        self.free.notified().await;
    }
}

/// Задача сделки монеты кончилась (ride_guard.rs Drop, после освобождения монеты): её ожидание с принятым ответом снимается,
/// команда просыпается. Принимает: монету; boarded — задача уже вела сделку в «идущих» (ждущая сделка держит замок монеты
/// целиком, до «идущих» не доходит) — тогда ничего. Ошибок нет.
pub fn released(coin: &CoinKey, boarded: bool) {
    if boarded || LIVE.load(Ordering::Acquire) == 0 {
        return;
    }
    let gone: Vec<Arc<Seat>> = list(|l| {
        let mine: Vec<String> = l.iter().filter(|(_, s)| s.coin == *coin).map(|(id, _)| id.clone()).collect();
        mine.iter().filter_map(|id| l.remove(id)).collect()
    });
    for s in gone {
        s.free.notify_one();
    }
}
