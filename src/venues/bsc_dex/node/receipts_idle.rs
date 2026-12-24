//! Файл: venues/bsc_dex/node/receipts_idle.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд по review-2b «Перепроверка 2», С-2б-3 п. 1–2) — свой поток ОС
//! разбора блоков последователем вселенной (node/receipts_follow.rs), уступающий рынку по построению:
//! - поток один на последователя (std::thread, не общий пул spawn_blocking), при старте понижает себе приоритет до nice 19
//!   (setpriority PRIO_PROCESS, 0 — на Linux/NPTL nice — свойство потока), итог — в журнал бота (пишет задача последователя).
//!   Решение 639: SCHED_IDLE не ставится. До него код звал sched_setscheduler из libc, а в musl (сборка для сервера) это
//!   заглушка ENOSYS — на сервере всегда стоял nice 19. Прямой системный вызов сработал бы, но поток берёт общий замок
//!   предела счёта (gateway/cpu_budget.rs): вытесненный с ним поток SCHED_IDLE задержал бы счёт сделки — проект 640;
//! - блок N поток начинает только когда счётчик подтверждений РЫНОЧНОЙ ленты (node/log_rx.rs Acks) — ноль: раздача
//!   рынку кончилась и все читатели подписок рынка забрали её логи (в т.ч. блока N); ждёт без опроса — спит до
//!   unpark того, кто обнулил счётчик (С-2б-4), не дольше срока dex_dex.follow_wait_max_ms (вышел — блок не
//!   разбирается, задача последователя ставит «сброс» вселенной); то же перед каждой подпиской (receipts_index.rs);
//! - место яруса Background предела счёта (gateway/cpu_budget.rs) поток берёт ПОСЛЕ ожидания и держит на время
//!   разбора блока — учтён в cpu.threads_max наравне с потоками котировки (С-2б-4: сон места не занимает).
//!
//! Кто вызывает: node/receipts_follow.rs (run).
//! От чего зависит: receipts.rs (Feed), receipts_index.rs (deliver_indexed), log_rx.rs (wait_zero), gateway/cpu_budget.rs,
//! libc (Linux).
//! Настройки: cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc [система], dex_dex.follow_wait_max_ms [площадка DEX]
//! — числа передаёт задача последователя на каждый блок.

use std::sync::mpsc as smpsc;
use std::time::Instant;

use serde_json::Value;
use tokio::sync::oneshot;

use crate::gateway::cpu_budget::{self, Limits, Tier};

use super::log_rx::Unread;
use super::receipts::Feed;

/// Блок на разбор: лента последователя, логи, номер, пределы счёта (None — без предела), срок ожидания рынка (None —
/// без срока), сигнал итога (true — разобран, false — срок ожидания вышел).
pub(super) struct Job {
    pub f: Feed,
    pub logs: Vec<Value>,
    pub n: u64,
    pub lim: Option<Limits>,
    pub until: Option<Instant>,
    pub done: oneshot::Sender<bool>,
}

/// Итог понижения политики потока: какая стоит (None — никакая) и пояснение для журнала.
pub(super) struct Lowered {
    pub policy: Option<&'static str>,
    pub why: Option<String>,
}

/// Наименьший приоритет nice Linux (диапазон −20…19 — setpriority(2)).
#[cfg(target_os = "linux")]
const NICE_LOWEST: libc::c_int = 19;

/// Запускает поток разбора; `market` — счёт подтверждений рыночной ленты, `rt` — среда tokio (место предела счёта).
/// Возвращает: канал блоков и итог понижения политики (приходит из потока при старте). Ошибки: ОС не дала поток.
pub(super) fn spawn(
    market: Unread,
    rt: tokio::runtime::Handle,
) -> Result<(smpsc::Sender<Job>, oneshot::Receiver<Lowered>), String> {
    let (tx, jobs) = smpsc::channel::<Job>();
    let (ptx, prx) = oneshot::channel();
    std::thread::Builder::new()
        .name("arb-universe-follow".into())
        .spawn(move || {
            let _ = ptx.send(lower());
            while let Ok(job) = jobs.recv() {
                let ok = parse(&job, &market, &rt);
                let _ = job.done.send(ok);
            }
        })
        .map_err(|e| format!("поток разбора последователя вселенной не запущен: {e}"))?;
    Ok((tx, prx))
}

/// Один блок: ждать подтверждений рынка (срок), место Background, начало (наблюдателю), разбор. Возвращает: false —
/// срок ожидания вышел (блок не разобран). Ошибок нет.
fn parse(job: &Job, market: &Unread, rt: &tokio::runtime::Handle) -> bool {
    if !market.wait_zero(job.until) {
        return false;
    }
    let _permit = job.lim.map(|l| rt.block_on(cpu_budget::acquire(l, Tier::Background)));
    job.f.note_start(job.n);
    job.f.deliver_indexed(&job.logs, job.n, market, job.until)
}

/// Понижает приоритет вызывающего потока до nice 19 (см. шапку). Ошибок нет (итог — в Lowered).
#[cfg(target_os = "linux")]
fn lower() -> Lowered {
    // SAFETY: вызов libc без указателей; who 0 — вызывающий поток (Linux/NPTL).
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE_LOWEST) } == 0 {
        return Lowered {
            policy: Some("nice 19"),
            why: Some("стоит nice 19, SCHED_IDLE не ставится (решение 639)".into()),
        };
    }
    let nice = std::io::Error::last_os_error();
    Lowered {
        policy: None,
        why: Some(format!("nice 19 не поставлен: {nice}")),
    }
}

/// Не Linux: политики планировщика Linux нет — поток с обычным приоритетом, запись в журнал. Ошибок нет.
#[cfg(not(target_os = "linux"))]
fn lower() -> Lowered {
    Lowered {
        policy: None,
        why: Some("nice — только на Linux".into()),
    }
}
