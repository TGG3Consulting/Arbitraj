//! Файл: gateway/cpu_budget.rs
//! Что делает: решение 336 (задача t157) — общий предел потоков тяжёлого счёта процесса с приоритетом: путь сделки выше
//! расчёта кандидатов, кандидаты выше фона. Тяжёлый счёт — котировка DEX вне рабочих потоков tokio (адаптер DEX,
//! quote/cpu.rs) и её вспомогательные потоки (отбор путей, сплит, сборка графа, поиск циклов — quote/par.rs). Каждый
//! такой поток держит одно место. Мест — cpu.threads_max; из них cpu.reserve_deal берёт только путь сделки, а
//! cpu.reserve_calc — только путь сделки и кандидаты (фон их не берёт). Так под приём WebSocket, таймеры, узел и
//! исполнение остаются ядра (рабочие потоки tokio вне предела), а фон не вытесняет кандидатов, кандидаты — сделку.
//! Ярусы (Tier) по признакам задачи шлюза: финальная котировка (quote_stage) или котировка исполнения (patience) —
//! путь сделки; класс срочности Trade (urgency) — кандидат; остальное (живой экран, проверки, фон) — фон.
//! Ярус может задать вызывающий на задачу (scope): путь сделки — core/executor.rs (вся задача сделки, в т.ч. предпроверка; её дочерние задачи — carry),
//! план цикла DEX ↔ DEX — core/cycle_plan.rs (кандидат). Освобождение будит одного ждущего самого важного яруса.
//! Ожидание места — внутри срока расчёта (profit.calc_timeout_ms): брошенный расчёт бросает и ожидание (место не
//! занимает). Смена настроек на лету: занятые места доживают, новые — по новым числам.
//! Не задана cpu.threads_max или 0 — общего предела нет (как до 336).
//! Решение 582 (часть B): места, ждущие и побудка — gateway/cpu_budget_wake.rs (один замок, relay при освобождении,
//! уходе ждущего и смене пределов; пинок сторожа; снимок). Здесь — ярусы, пределы, scope и необязательная работа.
//! Кто вызывает: venues/bsc_dex/quote/cpu.rs (acquire), venues/bsc_dex/quote/par.rs (try_acquire), core/executor.rs и
//! core/cycle_plan.rs (scope), core/calc_pulse.rs (snapshot, kick_all — через реэкспорт),
//! core/ride_pair.rs (tier_of, limits, snapshot — решение 680).
//! От чего зависит: settings (чтение), gateway/urgency.rs (класс), gateway/cpu_budget_wake.rs.
//! Настройки: cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc (вся система; необязательные).

use std::future::Future;

use crate::settings::read::At;
use crate::settings::store::Store;

use super::urgency::Urgency;

/// Ярус счёта. Меньше — важнее.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Путь сделки: финальная котировка, котировка исполнения.
    Deal,
    /// Расчёт кандидата (класс Trade без признака финальной).
    Calc,
    /// Всё остальное: живой экран, проверки, фон.
    Background,
}

/// Пределы из настроек.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// cpu.threads_max — мест всего.
    pub total: usize,
    /// cpu.reserve_deal — мест только для пути сделки.
    pub reserve_deal: usize,
    /// cpu.reserve_calc — мест только для пути сделки и кандидатов.
    pub reserve_calc: usize,
}

impl Limits {
    /// Сколько мест всего может быть занято, чтобы ярус `t` взял ещё одно. Ошибок нет.
    pub fn cap(&self, t: Tier) -> usize {
        match t {
            Tier::Deal => self.total,
            Tier::Calc => self.total.saturating_sub(self.reserve_deal),
            Tier::Background => self
                .total
                .saturating_sub(self.reserve_deal)
                .saturating_sub(self.reserve_calc),
        }
    }
}

pub use super::cpu_budget_wake::{CpuSnap, Permit, acquire, kick_all, snapshot};

tokio::task_local! {
    /// Ярус счёта, заданный вызывающим на задачу (путь сделки — core/executor.rs; план цикла DEX ↔ DEX —
    /// core/cycle_plan.rs). Сильнее класса срочности.
    static TIER: Tier;
}

/// Что делает: работа с заданным ярусом счёта (котировки DEX внутри неё берут места этого яруса). Принимает: ярус,
/// работу. Возвращает: её итог. Ошибок нет.
pub async fn scope<F: Future>(t: Tier, work: F) -> F::Output {
    TIER.scope(t, work).await
}

/// Решение 618 (К10): работа для `tokio::spawn` с ярусом ТЕКУЩЕЙ задачи (задача tokio task_local не наследует): без этого
/// счёт дочерней задачи сделки шёл ярусом кандидата. Ярус читается сразу, до spawn; не задан — работа без яруса. Зовёт
/// urgency::inherit (вместе с классом). Ошибок нет.
pub fn carry<F: Future>(work: F) -> impl Future<Output = F::Output> {
    let tier = TIER.try_with(|t| *t).ok();
    async move {
        match tier {
            Some(t) => TIER.scope(t, work).await,
            None => work.await,
        }
    }
}

/// Пределы из настроек. Принимает: хранилище настроек. Возвращает: None — cpu.threads_max не задана или 0 (предела
/// нет); резервы не заданы — 0. Ошибок нет (ошибка чтения — как «не задана»).
pub fn limits(s: &Store) -> Option<Limits> {
    let read = |n: &str| {
        s.integer(n, At::default())
            .ok()
            .and_then(|v| usize::try_from(v).ok())
    };
    let total = read("cpu.threads_max").filter(|t| *t > 0)?;
    Some(Limits {
        total,
        reserve_deal: read("cpu.reserve_deal").unwrap_or(0),
        reserve_calc: read("cpu.reserve_calc").unwrap_or(0),
    })
}

/// Ярус по признакам задачи. Принимает: класс срочности (None — не задан), признак пути сделки (финальная котировка
/// или котировка исполнения). Возвращает: ярус: путь сделки — Deal; иначе ярус, заданный вызывающим (scope); иначе
/// класс Trade — Calc, прочее — Background. Ошибок нет.
pub fn tier_of(class: Option<Urgency>, deal: bool) -> Tier {
    if deal {
        return Tier::Deal;
    }
    if let Ok(t) = TIER.try_with(|t| *t) {
        return t;
    }
    if class == Some(Urgency::Trade) {
        Tier::Calc
    } else {
        Tier::Background
    }
}

/// Взять место без ожидания. Принимает: пределы, ярус. Возвращает: место или None (мест яруса нет). Ошибок нет.
/// Решение 582: пределы запоминаются как последние — поднятые на лету будят ждущих (cpu_budget_wake.rs take).
pub fn try_acquire(lim: Limits, t: Tier) -> Option<Permit> {
    super::cpu_budget_wake::take(Some(lim), t)
}

tokio::task_local! { static OPTIONAL_QUOTE: (); }

pub async fn optional_quote<F: Future>(work: F) -> F::Output {
    OPTIONAL_QUOTE.scope((), work).await
}

pub fn is_optional_quote() -> bool {
    OPTIONAL_QUOTE.try_with(|_| ()).is_ok()
}

/// Extra work may use only a free background slot in a configuration with a
/// separate deal reserve. It never joins the queue ahead of another quote:
/// the waiters check and the take share one lock (cpu_budget_wake.rs take_spare).
pub fn try_optional(limits: Option<Limits>) -> Option<Permit> {
    let lim = limits.filter(|l| l.reserve_deal > 0)?;
    super::cpu_budget_wake::take_spare(lim)
}

/// Сколько мест занято сейчас (для замера и тестов). Ошибок нет.
pub fn used() -> usize {
    snapshot().used
}
