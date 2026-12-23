//! Файл: core/ride_cross_log.rs
//! Что делает: решение 594 — журнал core.ride_cross: «монета Y после X: −0,04 %» при смене набора чужих продаж
//! направления; отказ «после чужих не исполним» — отдельно по причинам (край прочитанной карты тиков; не хватает
//! ликвидности) со счётчиками с запуска. Один и тот же набор не повторяется: подбор объёма зовёт расчёт десятки раз.
//! Кто вызывает: ride_cross.rs (note, unread), ride_cross_tail.rs (Book.log).
//! От чего зависит: deps.rs (журнал), engine.rs, gateway/quote_ahead.rs (EDGE).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use rust_decimal::Decimal;

use crate::core::types::{Direction, Quote};
use crate::gateway::errors::GatewayResult;
use crate::gateway::quote_ahead::{AheadSell, EDGE};
use crate::storage::journal::Level;

use super::engine::{Core, lk};

/// Память журнала (Book.log).
#[derive(Default)]
pub struct Log {
    /// (направление, отказ ли) → набор сделок, о котором уже записано.
    told: Mutex<HashMap<(Direction, bool), Vec<String>>>,
    /// Отказов: край карты тиков; не хватает ликвидности.
    edge: AtomicU64,
    short: AtomicU64,
    /// Сделки с нечитаемым планом: уже встречены; тексты, ещё не записанные в журнал.
    seen: Mutex<HashSet<String>>,
    fresh: Mutex<Vec<String>>,
}

impl Log {
    /// Что делает: план идущей сделки не читается — строка один раз на сделку (пишет unread ниже). Ошибок нет.
    pub fn unread(&self, deal: &str, why: &str) {
        if lk(&self.seen).insert(deal.to_string()) {
            let text = format!("сделка {deal} в сдвиг цены не входит: план не читается — {why}");
            lk(&self.fresh).push(text);
        }
    }

    /// Набор сделок направления новый (или сменился)? Запоминает. Ошибок нет.
    fn changed(&self, d: &Direction, refused: bool, ids: &[String]) -> bool {
        let mut m = lk(&self.told);
        let key = (d.clone(), refused);
        if m.get(&key).is_some_and(|x| x == ids) {
            return false;
        }
        m.insert(key, ids.to_vec());
        true
    }
}

/// Что делает: накопленные строки о нечитаемых планах — в журнал. Принимает: ядро, направление. Ошибок нет.
pub async fn unread(core: &Core, d: &Direction) {
    let all = std::mem::take(&mut *lk(&core.inner.cross.log.fresh));
    for text in all {
        write(core, d, Level::Warn, text).await;
    }
}

/// Что делает: итог quote_after — счётчик отказа и строка при смене набора (шапка). Принимает: ядро, направление,
/// чужие продажи, котировку до сдвига, итог. Ошибок нет.
pub async fn note(
    core: &Core,
    d: &Direction,
    ahead: &[AheadSell],
    was: &Quote,
    now: &GatewayResult<Quote>,
) {
    let log = &core.inner.cross.log;
    let ids: Vec<String> = ahead.iter().map(|a| a.deal.clone()).collect();
    let names = ahead
        .iter()
        .map(|a| format!("{} ({})", a.asset.ticker, a.deal))
        .collect::<Vec<_>>()
        .join(", ");
    let coin = &d.asset.ticker;
    match now {
        Ok(q) => {
            if !log.changed(d, false, &ids) {
                return;
            }
            let pct = if was.avg_price > Decimal::ZERO {
                (q.avg_price / was.avg_price - Decimal::ONE) * Decimal::ONE_HUNDRED
            } else {
                Decimal::ZERO
            };
            let pct = pct.round_dp(4).normalize();
            let text = format!(
                "{coin} после {names}: цена продажи {pct}% (объём {})",
                was.qty
            );
            write(core, d, Level::Info, text).await;
        }
        Err(e) => {
            let n = if e.message.contains(EDGE) {
                &log.edge
            } else {
                &log.short
            };
            n.fetch_add(1, Ordering::Relaxed);
            if !log.changed(d, true, &ids) {
                return;
            }
            let (edge, short) = (
                log.edge.load(Ordering::Relaxed),
                log.short.load(Ordering::Relaxed),
            );
            let text = format!(
                "{coin} после {names}: объём {} не исполним — {}; отказов с запуска: край карты тиков {edge}, не \
                 хватает ликвидности {short}",
                was.qty, e.message
            );
            write(core, d, Level::Info, text).await;
        }
    }
}

/// Строка журнала core.ride_cross. Ошибок нет.
async fn write(core: &Core, d: &Direction, level: Level, text: String) {
    let deps = &core.inner.deps;
    deps.log(level, "core.ride_cross", Some(&d.sell_on.0), text, None)
        .await;
}
