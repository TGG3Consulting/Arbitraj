//! Файл: venues/bsc_dex/thread_nice.rs
//! Что делает: понижает приоритет вызывающего потока ОС до nice 19 (вынесено из node/receipts_idle.rs, решения 570 и 639;
//! решение 668 — и для потоков расчёта кругов). setpriority PRIO_PROCESS, 0: на Linux/NPTL nice — свойство потока.
//!
//! Осторожно: новый поток получает nice создателя, а поднять его обратно без прав нельзя. Из пониженного потока поэтому нельзя
//! звать spawn_blocking: tokio создаёт поток общего пула прямо в вызывающем, и он достался бы потом счёту сделки.
//! Кто вызывает: node/receipts_idle.rs (разбор последователя), quote/cycle_uni_spread.rs (расчёт кругов).
//! От чего зависит: libc (Linux). Настройки: нет.

/// Итог понижения политики потока: какая стоит (None — никакая) и пояснение для журнала.
pub struct Lowered {
    pub policy: Option<&'static str>,
    pub why: Option<String>,
}

/// Наименьший приоритет nice Linux (диапазон −20…19 — setpriority(2)).
#[cfg(target_os = "linux")]
const NICE_LOWEST: libc::c_int = 19;

/// Понижает приоритет вызывающего потока до nice 19 (см. шапку). Ошибок нет (итог — в Lowered).
#[cfg(target_os = "linux")]
pub fn lower() -> Lowered {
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
pub fn lower() -> Lowered {
    Lowered {
        policy: None,
        why: Some("nice — только на Linux".into()),
    }
}
