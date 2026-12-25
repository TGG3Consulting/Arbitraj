//! Файл: venues/bsc_dex/quote/cpu_circle.rs
//! Что делает: решение 667 — своя доля потоков счёта у DEX ↔ DEX (dex_dex.calc_threads_max = N площадки): подбор входа круга — не больше
//! N мест сразу, проход поиска кругов и отбор пулов (фоновый ярус) — отдельно не больше N. Подбор не ждёт прохода и наоборот.
//!
//! Взаимного ожидания нет: ждут по одному и с пустыми руками. Доля занята — ждём её, не взяв места общего предела
//! (gateway/cpu_budget.rs), то есть не задерживая сделки с биржами; ждём общего предела — доля свободна для другого расчёта. Место
//! доли берётся только вместе с местом общего предела; за время ожидания её заняли — место возвращается, ожидание сначала.
//!
//! Не касается: сделок с биржами (их окружение — не взгляд кругов), самой сделки круга (ярус сделки) и работы внутри уже занятого
//! места. Не задана или не задан cpu.threads_max — как раньше.
//! Кто вызывает: quote/cpu.rs run. От чего зависит: ctx.rs, gateway/cpu_budget.rs, settings/circle_view.rs.
//! Настройки: dex_dex.calc_threads_max [площадка DEX].

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::gateway::cpu_budget::{self, Limits, Permit, Tier};

use super::super::ctx::Ctx;

/// Доли площадок: (id, фоновая ли) → (значение настройки, места).
type Shares = HashMap<(&'static str, bool), (u64, Arc<Semaphore>)>;

static SHARES: LazyLock<Mutex<Shares>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Доля яруса. None — предел не задан. Новое значение действует на следующие расчёты. Ошибок нет.
fn share(ctx: &Ctx, tier: Tier) -> Option<Arc<Semaphore>> {
    let n = ctx.int("dex_dex.calc_threads_max").ok().filter(|n| *n > 0)?;
    let mut all = SHARES.lock().unwrap_or_else(|p| p.into_inner());
    let new = || (n, Arc::new(Semaphore::new(usize::try_from(n).unwrap_or(usize::MAX).min(Semaphore::MAX_PERMITS))));
    let x = all.entry((ctx.place.id, tier == Tier::Background)).or_insert_with(new);
    if x.0 != n {
        *x = new();
    }
    Some(x.1.clone())
}

/// Место расчёта круга: доля (None — не задана) и общий предел. Ошибок нет.
pub async fn enter(ctx: &Ctx, lim: Limits, tier: Tier) -> (Option<OwnedSemaphorePermit>, Permit) {
    let Some(own) = share(ctx, tier) else {
        return (None, cpu_budget::acquire(lim, tier).await);
    };
    loop {
        // Дождались свободного места доли и сразу вернули: держать его, ожидая общий предел, нельзя.
        drop(own.clone().acquire_owned().await);
        let place = cpu_budget::acquire(lim, tier).await;
        if let Ok(mine) = own.clone().try_acquire_owned() {
            return (Some(mine), place);
        }
    }
}
