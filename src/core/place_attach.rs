//! Файл: core/place_attach.rs
//! Что делает: решение 579 (этап 1; проект nocex/design.md §1, суды 11:35 О-1 (б), 11:50 Б1, 11:55 Р3-Б1) — учёт
//! прикрепления Площадки DEX (голова, канал ядра, кошельки, чаевые, книги RFQ — без рыночной подписки) на стороне ядра:
//! - `cexless(dex)` — у сети этой площадки DEX нет биржи, которая работает в фоне (net_off::live), вида Cex и со строкой
//!   маппинга на этой DEX (accounts row_at, решение 540). Образец — venues/bsc_dex/universe_link.rs cex_configured, но по
//!   net_off::live: с ним расходится только в сторону Площадки (выключенная биржа со строкой — Р3-Н9);
//! - `sync` — прежний subscribe::sync (без изменений) и затем `kick`: для каждой площадки DEX, у которой сменилась пара
//!   (жива, cexless), — фоновая задача `attach_place(канал ядра, cexless)` (жива) или `detach_place()` (выключена).
//!   Пересборка (rebuild.rs) задачу не ждёт (Н13); задача — одна на площадку (отметка «идёт»), в конце сверяет пару
//!   заново и повторяет, если та сменилась, пока шла; ошибка — одна запись core.subscribe, повтор — на следующей
//!   пересборке. Отмена — только остановкой процесса; итог идемпотентен (повтор attach тем же каналом — ничего, И4).
//! - этап 2 (Н1 критики реализации этапа 1): адаптер прочитал «жива» = нет в момент attach — отказ (NotApplicable);
//!   отданное не запоминается, следующая пересборка (venue.enabled — настройка справочника) повторит attach.
//!
//! Порядок attach / detach и остановки подписки не важен: адаптер читает «жива» сам в момент перехода.
//! - решение 616 (Ф5): `watch` — кошельки или строки маппинга изменились (Accounts::subscribe) — тот же толчок сразу, без
//!   пересборки справочника; до первой пересборки — ничего (порядок старта прежний).
//!
//! Кто вызывает: core/rebuild.rs (sync вместо subscribe::sync), core/engine.rs (watch).
//! От чего зависит: core/subscribe.rs (sync), core/net_off.rs (live), gateway (Venue::attach_place / detach_place),
//! settings/accounts (row_at).
//! Настройки: venue.enabled (через net_off::live) — только чтение; новых нет.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::engine::{Core, lk, rd};

/// Что отдано адаптеру площадки DEX: прикреплена (с cexless) или откреплена.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Attach { cexless: bool },
    Detach,
}

/// Отданное и отметка «идёт» одной площадки DEX.
#[derive(Default)]
struct Slot {
    /// Последнее, что адаптер принял (Ok). None — ничего (как Detach: Площадки нет).
    sent: Option<Want>,
    running: bool,
}

/// Память учёта прикрепления (поле Inner.place579). Писатели: kick и задача своей площадки.
#[derive(Default)]
pub struct Memory {
    slots: Mutex<HashMap<VenueId, Slot>>,
}

/// Что делает: нужно ли отдать адаптеру `want` — отданное другое (ничего = Detach) и задача не идёт. Принимает:
/// отданное, нужное, идёт ли задача. Возвращает: да/нет. Ошибок нет.
pub fn due(sent: Option<Want>, want: Want, running: bool) -> bool {
    !running && sent.unwrap_or(Want::Detach) != want
}

/// Что делает: у сети площадки DEX `dex` нет живой биржи со строкой маппинга на этой DEX (см. шапку). Принимает: ядро,
/// площадку DEX. Возвращает: да — бирж сети нет. Ошибок нет. Вызывать вне замка видов площадок.
pub fn cexless(core: &Core, dex: &VenueId) -> bool {
    let cexes: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    let acc = core.inner.deps.settings.accounts();
    !cexes
        .iter()
        .any(|c| super::net_off::live(core, c) && acc.row_at(&c.0, &dex.0).is_some())
}

/// Что делает: нужное площадке DEX сейчас — жива (net_off::live) → Attach с cexless, иначе Detach. Ошибок нет.
fn want_now(core: &Core, dex: &VenueId) -> Want {
    if super::net_off::live(core, dex) {
        Want::Attach {
            cexless: cexless(core, dex),
        }
    } else {
        Want::Detach
    }
}

/// Что делает: прежний subscribe::sync (без изменений), затем толчок прикрепления Площадок. Принимает: ядро,
/// включённые площадки (как у sync). Ошибок нет.
pub(super) async fn sync(core: &Core, enabled: &[(VenueId, VenueKind)]) {
    super::subscribe::sync(core, enabled).await;
    kick(core);
}

/// Снимает отметку «идёт» при любом конце задачи (в том числе паника) — следующий толчок запустит снова.
struct Running(Core, VenueId);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(s) = lk(&self.0.inner.place579.slots).get_mut(&self.1) {
            s.running = false;
        }
    }
}

/// Что делает: по каждой площадке DEX шлюза, у которой нужное отличается от отданного и задача не идёт, — фоновая
/// задача (rebuild не ждёт, Н13). Принимает: ядро. Ошибок нет.
fn kick(core: &Core) {
    let dexes: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Dex)
        .map(|(v, _)| v.clone())
        .collect();
    for dex in dexes {
        let want = want_now(core, &dex);
        {
            let mut slots = lk(&core.inner.place579.slots);
            let slot = slots.entry(dex.clone()).or_default();
            if !due(slot.sent, want, slot.running) {
                continue;
            }
            slot.running = true;
        }
        tokio::spawn(run(Running(core.clone(), dex)));
    }
}

/// Что делает: следит за кошельками и маппингом (см. шапку) — толчок на каждое изменение. Принимает: ядро. Ошибок нет.
pub(super) async fn watch(core: Core) {
    let mut rx = core.inner.deps.settings.accounts().subscribe();
    while rx.changed().await.is_ok() {
        if !lk(&core.inner.place579.slots).is_empty() {
            kick(&core);
        }
    }
}

/// Что делает: задача одной площадки — отдаёт нужное, пока оно отличается от отданного (пара могла смениться, пока
/// шёл вызов). Принимает: охрану отметки «идёт». Ошибок нет: сбой — запись core.subscribe и конец (повтор — толчок).
async fn run(guard: Running) {
    let (core, dex) = (guard.0.clone(), guard.1.clone());
    loop {
        let want = want_now(&core, &dex);
        let sent = lk(&core.inner.place579.slots)
            .get(&dex)
            .and_then(|s| s.sent);
        if !due(sent, want, false) {
            // Смена, пришедшая между этой сверкой и снятием отметки «идёт», видела задачу идущей — сверяем ещё раз.
            drop(guard);
            kick(&core);
            return;
        }
        let res = match core.inner.deps.gw.get(&dex).await {
            Ok(v) => match want {
                Want::Attach { cexless } => {
                    v.attach_place(core.inner.market_tx.clone(), cexless).await
                }
                Want::Detach => v.detach_place().await,
            },
            Err(e) => Err(e),
        };
        if let Err(e) = res {
            let msg = format!(
                "Площадка DEX не прикреплена: {} — повтор при следующей пересборке",
                e.message
            );
            core.inner
                .deps
                .log(Level::Warn, "core.subscribe", Some(&dex.0), msg, None)
                .await;
            return;
        }
        if let Some(s) = lk(&core.inner.place579.slots).get_mut(&dex) {
            s.sent = Some(want);
        }
    }
}

#[cfg(test)]
#[path = "place_attach_tests.rs"]
mod tests;
