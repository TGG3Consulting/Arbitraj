//! Файл: venues/bsc_dex/node/queue_bell.rs
//! Что делает: решение 582 (часть A) — побудка очереди узла без стада. Раньше каждая выдача, уход и пауза будили ВСЕХ
//! ждущих (notify_waiters), и каждый под одним замком считал выбор (O(N) пробуждений × выбор на выдачу). Теперь у
//! каждого ждущего свой колокол (Notify, по номеру прихода), а State.bells.rung — кому звонили последним. ring: после
//! мутации (приход, выдача, уход, hold) и после каждого пробуждения невыбранного — выбор считается под замком; сменился
//! (не тот, кому звонили) — rung = он и notify_one его колоколу ПОСЛЕ снятия замка (разрешение копится, звонок до
//! начала ожидания не теряется — G7). Звонок тому же — ничего (пинг-понга нет). Смена правила (доли, темп, окно) и
//! пинок сторожа (kick) — звонок всем.
//! Кто вызывает: node/queue.rs (take_inner, Ticket::drop, hold), node/board_reg.rs (kick — сторож расчётов).
//! От чего зависит: node/queue.rs (Pace, State), node/queue_pick.rs (Key), tokio (Notify).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};

use tokio::sync::Notify;
use tokio::time::Instant;

use super::queue::{Pace, State};
use super::queue_pick::Key;

/// Колокола ждущих и последний, кому звонили.
#[derive(Default)]
pub struct Bells {
    /// Номер прихода → колокол ждущего (снимается при выдаче и уходе).
    map: HashMap<u64, Arc<Notify>>,
    /// Кому звонили последним (выбранный на момент звонка).
    rung: Option<Key>,
}

impl Bells {
    /// Новый колокол ждущего. Принимает: номер прихода. Возвращает: колокол. Ошибок нет.
    pub fn add(&mut self, seq: u64) -> Arc<Notify> {
        let b = Arc::new(Notify::new());
        self.map.insert(seq, b.clone());
        b
    }

    /// Снять колокол (выдача или уход). Ошибок нет.
    pub fn remove(&mut self, seq: u64) {
        self.map.remove(&seq);
    }

    /// Сколько колоколов (утечка видна в снимке — FMEA 8). Ошибок нет.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Пуст ли список колоколов. Ошибок нет.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

impl Pace {
    /// Звонок выбранному, если выбор сменился (см. шапку). Принимает: замок состояния (снимается здесь), сейчас, кто
    /// звонит (`me`: выбран он сам — колокол не нужен, он проверит себя сразу; None — звонит не ждущий). Ошибок нет.
    pub(super) fn ring(&self, mut st: MutexGuard<'_, State>, now: Instant, me: Option<Key>) {
        let chosen = st.line.chosen(now);
        if chosen == st.bells.rung {
            return;
        }
        st.bells.rung = chosen;
        let bell = chosen
            .filter(|k| Some(*k) != me)
            .and_then(|k| st.bells.map.get(&k.1).cloned());
        drop(st);
        if let Some(b) = bell {
            b.notify_one();
        }
    }

    /// Звонок всем ждущим (смена правила, пинок сторожа). Принимает: замок (снимается здесь), сейчас. Ошибок нет.
    pub(super) fn ring_all(&self, mut st: MutexGuard<'_, State>, now: Instant) {
        st.bells.rung = st.line.chosen(now);
        let all: Vec<Arc<Notify>> = st.bells.map.values().cloned().collect();
        drop(st);
        for b in all {
            b.notify_one();
        }
    }

    /// Решение 582 (И7): пинок сторожа расчётов — звонок всем ждущим и привратнику служб; места не выдаются, состояние
    /// не меняется (лишняя проверка под замком). Ошибок нет.
    pub fn kick(&self) {
        let st = self.lock();
        self.ring_all(st, Instant::now());
        self.wake.notify_waiters();
    }
}
