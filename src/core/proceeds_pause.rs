//! Файл: core/proceeds_pause.rs
//! Что делает: решение 571 — неудачи обмена выручки подряд по кошельку и пауза обмена (вынесено из proceeds_convert.rs):
//! откат / не попала / nonce занят отменой — +1; при risk.max_errors_in_row — обмен кошелька на паузе до человека
//! («Возобновить обмен выручки» — resume) и risk.stop «обмен выручки: N неудач подряд»; циклы не останавливаются.
//! Исполненный обмен обнуляет счёт.
//! Кто вызывает: core/proceeds_settle.rs (failed, ok), интерфейс этапа 7 (resume, paused).
//! От чего зависит: proceeds_convert.rs (память Converts, touch, wkey), settings, deps.rs.
//! Настройки: risk.max_errors_in_row [площадка DEX] (не задана — счёт идёт, паузы нет).

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::{Core, lk};
use super::proceeds_convert::{touch, wkey};

/// Что делает: неудача обмена кошелька (C5b): +1; при risk.max_errors_in_row — пауза обмена кошелька и risk.stop.
/// Принимает: ядро, площадку, кошелёк. Ошибок нет.
pub async fn failed(core: &Core, v: &VenueId, wallet: &str) {
    let wk = wkey(v, wallet);
    let at = At {
        venue: Some(&v.0),
        coin: None,
    };
    let max = core
        .inner
        .deps
        .settings
        .circle()
        .integer("risk.max_errors_in_row", at);
    let n = {
        let mut m = lk(&core.inner.cycles.convert.0);
        let n = m.fails.entry(wk.clone()).or_default();
        *n += 1;
        let n = *n;
        if max.as_ref().is_ok_and(|m| n >= *m) && !m.paused.insert(wk.clone()) {
            return;
        }
        n
    };
    if max.is_ok_and(|m| n >= m) {
        let t = format!(
            "Обмен выручки: {n} неудач подряд (risk.max_errors_in_row) — обмен кошелька {wallet} на {} на паузе до \
             «Возобновить обмен выручки»; циклы не останавливаются",
            v.0
        );
        core.inner
            .deps
            .log(Level::Warn, "core.proceeds", Some(&v.0), &t, None)
            .await;
        core.inner.deps.notify("risk.stop", Some(&v.0), &t).await;
    }
}

/// Обмен исполнен — счёт неудач кошелька 0. Ошибок нет.
pub fn ok(core: &Core, v: &VenueId, wallet: &str) {
    lk(&core.inner.cycles.convert.0)
        .fails
        .remove(&wkey(v, wallet));
}

/// Кнопка «Возобновить обмен выручки»: пауза и счёт сняты, флаг «новое». Ошибок нет.
pub fn resume(core: &Core, v: &VenueId, wallet: &str) {
    {
        let mut m = lk(&core.inner.cycles.convert.0);
        m.paused.remove(&wkey(v, wallet));
        m.fails.remove(&wkey(v, wallet));
    }
    touch(core, v);
}

/// Обмен кошелька на паузе (экран). Ошибок нет.
pub fn paused(core: &Core, v: &VenueId, wallet: &str) -> bool {
    lk(&core.inner.cycles.convert.0)
        .paused
        .contains(&wkey(v, wallet))
}
