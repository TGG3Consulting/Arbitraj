//! Файл: venues/bsc_dex/pools/asleep_tally.rs
//! Что делает: решение 694 — счёт одного круга перепроверки спящих пулов рынка и строка журнала dex.pool о нём: сколько спало и
//! почему, сколько прочитано, сменилось и разбужено, что не читается.
//! Кто вызывает: pools/asleep_lap.rs. От чего зависит: pools/{listen, depth_book}.rs. Настройки: нет.

use std::collections::HashMap;

use serde_json::json;

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::depth_book;
use super::listen::Pools;

/// Счёт круга, пулов.
#[derive(Debug, Default)]
pub(super) struct Tally {
    /// Прочитаны с начала круга и без него (каждым блоком, заново подключённой пачкой).
    pub fresh: usize,
    /// Состояние недостоверно.
    pub invalid: usize,
    /// Глубокие уже по памяти.
    pub deep: usize,
    /// Пустые; сюда же — без цены и на паузе (quote/emptiness.rs).
    pub empty: usize,
    /// Ликвидность есть, но её мало.
    pub small: usize,
    /// Глубину не посчитать: нет курса или настройки.
    pub no_rate: usize,
    pub read: usize,
    /// Состояние не то, что помнил бот.
    pub moved: usize,
    /// Названо пачкам на перечитывание.
    pub named: usize,
    pub failed: usize,
    /// Первая причина «не прочитан».
    pub why: Option<String>,
}

impl Tally {
    /// Итог круга в журнал. Принимает: окружение, (спало, секунд ушло, срок), разбужено с прошлого итога, сколько кругов подряд не
    /// читается пул. Ошибок нет.
    pub async fn report(&self, p: &Pools, (asleep, took, every): (usize, u64, u64), woken: usize, missed: &HashMap<PoolRef, u32>) {
        let mut text = format!(
            "Перепроверка спящих пулов рынка: круг за {took} с при сроке {every} с; спало {asleep}: прочитаны и без круга {}, \
             недостоверных {}, глубоких по памяти {}, пустых (и без цены, и на паузе) {}, мелких {}, глубину не посчитать (нет курса) {}; прочитано {}, сменилось {}, \
             названо пачкам {}; с прошлого итога разбужено {woken}, вместе с читаемыми каждым блоком",
            self.fresh, self.invalid, self.deep, self.empty, self.small, self.no_rate, self.read, self.moved, self.named
        );
        if let Some(why) = &self.why {
            text.push_str(&format!("; не прочитано {}, первая причина: {why}", self.failed));
        }
        let stuck: Vec<_> = missed.iter().filter(|x| *x.1 > 1).collect();
        if let Some((r, n)) = stuck.iter().max_by_key(|x| x.1) {
            let r = depth_book::label(r);
            text.push_str(&format!("; не читаются круг за кругом {}, дольше всех {r} — {n}", stuck.len()));
        }
        let data = json!({
            "asleep": asleep, "fresh": self.fresh, "invalid": self.invalid, "deep": self.deep, "empty": self.empty, "small": self.small,
            "no_rate": self.no_rate, "read": self.read, "moved": self.moved, "named": self.named, "woken": woken,
            "failed": self.failed, "stuck": stuck.len(), "lap_s": took,
        });
        p.ctx.log(Level::Info, "dex.pool", text, Some(data)).await;
    }
}
