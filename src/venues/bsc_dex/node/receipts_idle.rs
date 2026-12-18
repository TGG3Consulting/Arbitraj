//! Файл: venues/bsc_dex/node/receipts_idle.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд по review-2b «Перепроверка 2», С-2б-3 п. 1–2) — свой поток ОС
//! разбора блоков последователем вселенной (node/receipts_follow.rs), уступающий рынку по построению:
//! - поток один на последователя (std::thread, не общий пул spawn_blocking), при старте понижает себе политику
//!   планировщика Linux до SCHED_IDLE (sched_setscheduler(0, SCHED_IDLE) — 0 = вызывающий поток; libc 0.2.191
//!   unix/linux_like/linux/mod.rs, константа SCHED_IDLE — linux_l4re_shared.rs). Не вышло — nice 19 (setpriority
//!   PRIO_PROCESS, 0 — на Linux/NPTL nice — свойство потока) и запись в журнал бота (её пишет задача последователя);
//! - блок N поток начинает только когда счётчик подтверждений РЫНОЧНОЙ ленты (node/log_rx.rs Unread) — ноль: раздача
//!   рынку кончилась и все читатели подписок рынка забрали её логи (в т.ч. блока N); то же перед каждым куском
//!   подписок (receipts_index.rs) — новый блок рынка снова останавливает разбор;
//! - на время разбора блока поток держит место яруса Background предела счёта (gateway/cpu_budget.rs) — учтён в
//!   cpu.threads_max наравне с потоками котировки; место берёт задача последователя до передачи блока.
//!
//! Кто вызывает: node/receipts_follow.rs (run).
//! От чего зависит: receipts.rs (Feed), receipts_index.rs (deliver_indexed, wait_taken), log_rx.rs, libc (Linux).
//! Настройки: cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc [система] — через задачу последователя.

use std::sync::mpsc as smpsc;

use serde_json::Value;
use tokio::sync::oneshot;

use crate::gateway::cpu_budget::Permit;

use super::log_rx::Unread;
use super::receipts::Feed;

/// Блок на разбор: логи, номер, место предела счёта (None — без предела), сигнал «разобран».
pub(super) struct Job {
    pub logs: Vec<Value>,
    pub n: u64,
    pub permit: Option<Permit>,
    pub done: oneshot::Sender<()>,
}

/// Итог понижения политики потока: какая стоит (None — никакая) и почему не SCHED_IDLE.
pub(super) struct Lowered {
    pub policy: Option<&'static str>,
    pub why: Option<String>,
}

/// Наименьший приоритет nice Linux (диапазон −20…19 — setpriority(2)); запасной вариант решения С-2б-3 п. 2.
#[cfg(target_os = "linux")]
const NICE_LOWEST: libc::c_int = 19;

/// Запускает поток разбора ленты последователя `f`; `market` — счётчик подтверждений рыночной ленты.
/// Возвращает: канал блоков и итог понижения политики (приходит из потока при старте).
/// Ошибки: ОС не дала поток (текст).
pub(super) fn spawn(f: Feed, market: Unread) -> Result<(smpsc::Sender<Job>, oneshot::Receiver<Lowered>), String> {
    let (tx, jobs) = smpsc::channel::<Job>();
    let (ptx, prx) = oneshot::channel();
    std::thread::Builder::new()
        .name("arb-universe-follow".into())
        .spawn(move || {
            let low = lower();
            f.set_policy(low.policy);
            let _ = ptx.send(low);
            while let Ok(job) = jobs.recv() {
                Feed::wait_taken(&market);
                f.note_start(job.n);
                f.deliver_indexed(&job.logs, job.n, &market);
                drop(job.permit);
                let _ = job.done.send(());
            }
        })
        .map_err(|e| format!("поток разбора последователя вселенной не запущен: {e}"))?;
    Ok((tx, prx))
}

/// Понижает политику вызывающего потока: SCHED_IDLE, иначе nice 19. Ошибок нет (итог — в Lowered).
#[cfg(target_os = "linux")]
fn lower() -> Lowered {
    // SAFETY: sched_param — простая структура C, нули — допустимое значение (приоритет 0 обязателен для SCHED_IDLE).
    let p: libc::sched_param = unsafe { std::mem::zeroed() };
    // SAFETY: вызов libc с указателем на живую локальную структуру; pid 0 — вызывающий поток.
    let set = unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &p) };
    // SAFETY: чтение политики вызывающего потока.
    if set == 0 && unsafe { libc::sched_getscheduler(0) } == libc::SCHED_IDLE {
        return Lowered {
            policy: Some("SCHED_IDLE"),
            why: None,
        };
    }
    let idle = std::io::Error::last_os_error();
    // SAFETY: вызов libc без указателей; who 0 — вызывающий поток (Linux/NPTL).
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE_LOWEST) } == 0 {
        return Lowered {
            policy: Some("nice 19"),
            why: Some(format!("SCHED_IDLE не поставлен: {idle}")),
        };
    }
    let nice = std::io::Error::last_os_error();
    Lowered {
        policy: None,
        why: Some(format!("SCHED_IDLE не поставлен: {idle}; nice 19 не поставлен: {nice}")),
    }
}

/// Не Linux: политики планировщика Linux нет — поток с обычным приоритетом, запись в журнал. Ошибок нет.
#[cfg(not(target_os = "linux"))]
fn lower() -> Lowered {
    Lowered {
        policy: None,
        why: Some("SCHED_IDLE и nice — только на Linux".into()),
    }
}
