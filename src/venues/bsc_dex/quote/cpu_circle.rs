//! Файл: venues/bsc_dex/quote/cpu_circle.rs
//! Что делает: решение 667 — своя доля потоков счёта у DEX ↔ DEX (dex_dex.calc_threads_max площадки): проход поиска кругов, отбор и
//! расчёты плана вместе занимают не больше стольких мест сразу, остальные ждут здесь, ещё не взяв места общего предела
//! (gateway/cpu_budget.rs). Так расчёты кандидатов и проверки рынка не ждут кругов сверх этой доли.
//! Не касается: сделок с биржами (их окружение — не взгляд кругов), самой сделки круга (финальная котировка и перечтение перед
//! отправкой) и работы внутри уже занятого места. Не задана — как раньше: один поток прохода в фоне, у плана — до
//! size.parallel_points потоков ярусом кандидатов.
//! Кто вызывает: quote/cpu.rs run. От чего зависит: ctx.rs, settings/circle_view.rs. Настройки: dex_dex.calc_threads_max.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::super::ctx::Ctx;

/// Доли площадок: id → (значение настройки, места).
type Shares = HashMap<&'static str, (u64, Arc<Semaphore>)>;

static SHARES: LazyLock<Mutex<Shares>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Место своей доли. None — окружение не кругов или предел не задан. Новое значение действует на следующие расчёты. Ошибок нет.
pub async fn place(ctx: &Ctx) -> Option<OwnedSemaphorePermit> {
    if !ctx.settings.is_circle() {
        return None;
    }
    let n = ctx.int("dex_dex.calc_threads_max").ok().filter(|n| *n > 0)?;
    let share = {
        let mut all = SHARES.lock().unwrap_or_else(|p| p.into_inner());
        let new = || (n, Arc::new(Semaphore::new(usize::try_from(n).unwrap_or(usize::MAX).min(Semaphore::MAX_PERMITS))));
        let x = all.entry(ctx.place.id).or_insert_with(new);
        if x.0 != n {
            *x = new();
        }
        x.1.clone()
    };
    share.acquire_owned().await.ok()
}
