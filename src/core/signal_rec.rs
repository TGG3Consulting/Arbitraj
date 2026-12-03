//! Файл: core/signal_rec.rs
//! Что делает: этап 3 полного цикла (решение владельца 03.12.2026) — каждое решение по кандидату (вход или отказ:
//! полный расчёт, отсев по границе) и по циклу DEX ↔ DEX — одна запись журнала сигналов БЕЗ свёртки
//! (storage/signal_log.rs, формат — core/signal_line.rs). Существующие журналы и их свёртка не меняются.
//! На пути расчёта — только неблокирующая постановка в очередь: два чтения настроек из памяти, сравнение счётчика,
//! перемещение уже готовых данных (направление, причина, расчёт) в замыкание и отправка в неограниченный канал.
//! Сеть, вид направления и JSON считаются в замыкании — в потоке записи. Очередь полна (ждут ≥ signal_log.queue_max) —
//! запись теряется: счёт потерь (экран «Живой экран», блок «Журнал сигналов») и запись журнала core.signal_log_lost
//! (gateway/lost_log.rs: на 1-ю, 2-ю, 4-ю… потерю или не чаще log.events_lost_interval_s). Вызов никогда не ждёт.
//! Кто вызывает: core/candidates.rs (calc_one — отказ, accepted_timed — вход), core/sieve_log.rs (cut — отсев),
//! core/cycle_watch.rs (pass — отбор и итог циклов), api/signal_log.rs (status).
//! От чего зависит: storage/signal_log.rs, core/signal_line.rs, core/chain.rs, core/trade_ops.rs (kind),
//! gateway/lost_log.rs.
//! Настройки: signal_log.enabled, signal_log.queue_max (здесь); signal_log.rotate_s, zstd_level, max_mb, keep_days —
//! поток записи. Не задана любая из двух здесь или enabled = нет — не пишется (не потеря).

use chrono::Utc;
use serde_json::{Value, json};

use crate::core::types::{DexCycle, Direction};
use crate::gateway::contract::VenueKind;
use crate::gateway::lost_log::{Lost, Note};
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::storage::journal::Journal;
use crate::storage::signal_log::{Job, SignalFiles};

use super::engine::Core;
use super::signal_line::{self, Dir};

/// Вид записи журнала о потерях.
pub const LOST_KIND: &str = "core.signal_log_lost";

/// Что делает: включён ли журнал сигналов (signal_log.enabled = да). Только чтение памяти настроек. По нему вызывающий
/// решает, копировать ли данные, которые ему ещё нужны (вход — Calc идёт дальше в карточку). Ошибок нет.
pub fn wanted(core: &Core) -> bool {
    matches!(
        core.inner
            .deps
            .settings
            .flag("signal_log.enabled", At::default()),
        Ok(true)
    )
}

/// Что делает: постановка задачи в очередь без ожидания. Выключено / не задано — ничего; очередь полна — потеря со
/// счётом. Принимает: ядро, задачу. Ошибок нет.
fn push(core: &Core, job: impl FnOnce() -> Option<String> + Send + 'static) {
    if !wanted(core) {
        return;
    }
    let deps = &core.inner.deps;
    let Ok(max) = deps.settings.integer("signal_log.queue_max", At::default()) else {
        return;
    };
    offer(
        &core.inner.signal_files,
        max,
        &core.inner.signal_lost,
        &deps.settings,
        &deps.journal,
        Box::new(job),
    );
}

/// Что делает: постановка готовой задачи с пределом очереди: ждут ≥ max — потеря со счётом и записью журнала
/// core.signal_log_lost (lost_log.rs), иначе — в очередь. Никогда не ждёт. Принимает: файлы, предел, счёт потерь,
/// настройки и журнал (для записи о потере), задачу. Возвращает: true — поставлена. Ошибок нет.
pub fn offer(
    files: &SignalFiles,
    max: u64,
    lost: &Lost,
    settings: &Store,
    journal: &Journal,
    job: Job,
) -> bool {
    if files.queued() as u64 >= max {
        lost.hit(
            settings,
            journal,
            Note {
                kind: LOST_KIND,
                venue: None,
                what: "запись журнала сигналов потеряна (очередь signal_log.queue_max полна — диск не успевает)",
                last: String::new(),
            },
        );
        return false;
    }
    files.send(job);
    true
}

/// Вид направления по видам площадок (в потоке записи). None — площадки нет в реестре.
fn kind(core: &Core, d: &Direction) -> Option<String> {
    let k = |v: &crate::core::types::VenueId| {
        super::trade_ops::kind(core, v).ok().map(|k| match k {
            VenueKind::Cex => "cex",
            VenueKind::Dex => "dex",
        })
    };
    Some(format!("{}_{}", k(&d.buy_on)?, k(&d.sell_on)?))
}

/// Что делает: решение полного расчёта кандидата. Принимает (перемещением): ядро, направление, причину (None — вход),
/// расчёт (лучший найденный у отказа), итог входа, признак контрольного расчёта. Ошибок нет; не ждёт.
pub fn calc<C: serde::Serialize + Send + 'static>(
    core: &Core,
    d: Direction,
    reason: Option<String>,
    calc: Option<C>,
    start: Option<String>,
    audit: bool,
) {
    let at = Utc::now();
    let c = core.clone();
    push(core, move || {
        Some(signal_line::dir_line(Dir {
            at,
            src: "calc",
            net: super::chain::of_dir(&c, &d).map(|n| n.0),
            kind: kind(&c, &d),
            d: &d,
            reason: reason.as_deref(),
            calc: calc.and_then(|x| serde_json::to_value(x).ok()),
            sieve: None,
            start: start.as_deref(),
            audit,
        }))
    });
}

/// Что делает: отсев по границе (отказ без полного расчёта). Принимает: ядро, направление, причину, данные границы.
/// Ошибок нет; не ждёт.
pub fn sieve(core: &Core, d: Direction, reason: String, data: Value) {
    let at = Utc::now();
    let c = core.clone();
    push(core, move || {
        Some(signal_line::dir_line(Dir {
            at,
            src: "sieve",
            net: super::chain::of_dir(&c, &d).map(|n| n.0),
            kind: kind(&c, &d),
            d: &d,
            reason: Some(&reason),
            calc: None,
            sieve: Some(data),
            start: None,
            audit: false,
        }))
    });
}

/// Что делает: решение по циклу DEX ↔ DEX. Принимает (перемещением): ядро, сигнал, код отбора (None — нет), текст
/// причины (None и код None — вход), итог входа. Ошибок нет; не ждёт.
pub fn cycle(
    core: &Core,
    cy: DexCycle,
    code: Option<&'static str>,
    reason: Option<String>,
    start: Option<&'static str>,
) {
    let at = Utc::now();
    let c = core.clone();
    push(core, move || {
        let net = super::chain::chain_at(&c.inner.deps.settings, &cy.venue).map(|n| n.0);
        Some(signal_line::cycle_line(
            at,
            net,
            &cy,
            code,
            reason.as_deref(),
            start,
        ))
    });
}

/// Что делает: состояние для экрана — счётчики потока записи и потери. Ошибок нет.
pub fn status(core: &Core) -> Value {
    let s = core.inner.signal_files.status();
    json!({
        "enabled": wanted(core),
        "queued": s.queued,
        "written": s.written,
        "no_space": s.no_space,
        "used_bytes": s.used_bytes,
        "off": s.off,
        "lost": core.inner.signal_lost.total(),
    })
}
