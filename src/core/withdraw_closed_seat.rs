//! Файл: core/withdraw_closed_seat.rs
//! Что делает: решение 685 — место среди сделок, ждущих открытия вывода с одной биржи: наименьшее свободное. Конец ожидания — срок биржи
//! плюс место × шаг адаптера: сделки просыпаются по одной, а не залпом, от которого биржа закрыла бы вывод снова. Снимается в Drop.
//! Кто вызывает: withdraw_closed.rs (plan), withdraw_closed_wait.rs (держит). От чего зависит: engine.rs. Настроек нет.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use crate::core::types::VenueId;

use super::engine::Core;

/// Ядро (у тестов их несколько в процессе) и биржа.
type Queue = (usize, VenueId);

/// Занятые места ждущих.
static SEATS: LazyLock<Mutex<HashMap<Queue, BTreeSet<u32>>>> = LazyLock::new(Default::default);

/// Карта мест; отравленный замок — как есть. Ошибок нет.
fn seats() -> MutexGuard<'static, HashMap<Queue, BTreeSet<u32>>> {
    SEATS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Место среди ждущих (шапка).
pub struct Seat(Queue, u32);

impl Seat {
    /// Занимает наименьшее свободное место. Принимает: ядро, биржу. Ошибок нет.
    pub fn take(core: &Core, venue: &VenueId) -> Self {
        let queue = (Arc::as_ptr(&core.inner) as usize, venue.clone());
        let mut all = seats();
        let taken = all.entry(queue.clone()).or_default();
        let n = (0..u32::MAX).find(|n| !taken.contains(n)).unwrap_or_default();
        taken.insert(n);
        Self(queue, n)
    }

    /// Номер места с нуля. Ошибок нет.
    pub fn place(&self) -> u32 {
        self.1
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut all = seats();
        if let Some(taken) = all.get_mut(&self.0) {
            taken.remove(&self.1);
            if taken.is_empty() {
                all.remove(&self.0);
            }
        }
    }
}
