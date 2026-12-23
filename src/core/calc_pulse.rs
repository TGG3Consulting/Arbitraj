//! Файл: core/calc_pulse.rs
//! Что делает: решение 582 (часть E) — сторож «расчёты встали». Инцидент 19.12.2026 (бот Ethereum 8792): с 11:37:22 до
//! перезапуска 12:03 — ни одного законченного расчёта, в Telegram ничего. Задача запускается при старте ядра (работает и
//! в экземпляре без бирж, и в режиме «только DEX»); profit.calc_stall_alert_s (N, секунды) не задана — сторожа нет.
//! Раз в окно N — снимок счётчиков процесса (статики, как места счёта): тики, пересчёты монет начато / кончено,
//! направления посчитано / отложено по сроку по площадке, расчёты кандидатов начато / кончено (cand_cap.rs), поиски
//! циклов DEX ↔ DEX (cycle_pulse.rs), отвязанные котировки DEX (signal_deadline.rs), места счёта (cpu_budget) и очереди
//! узлов всех DEX (gateway/wait_board.rs). Правила за окно (judge): R1 — тики растут, а ни один пересчёт не кончился при
//! идущих; R2 — идут расчёты кандидатов, ни один не кончился; R3 — поиск циклов идёт дольше N; R4 — у площадки все
//! пересчёты окна отложены по сроку; R5 — старейший ждущий очереди узла ниже Trade ждёт дольше T (profit.calc_timeout_ms;
//! не задан — N); R6 — старейшая живая отвязанная котировка старше N (Н20); правила и подтверждение R4/R5 (Н3 критики
//! реализации: две монеты или два окна подряд) — core/calc_pulse_rules.rs. Порог одно правило: N ≥ 4·T; меньше — одна
//! запись Warn core.calc_pulse на пару (N, T).
//! Тревога: Ok → Stalled — core.calc_stalled (журнал Warn и уведомление, цифры окна); пока Stalled — каждое окно пинок
//! (И7): все ждущие мест счёта и очередей узла перепроверяют себя (места не выдаются, слоты не сбрасываются),
//! запись core.calc_kick; Stalled → Ok — core.calc_resumed с длительностью. Одна тревога и одно восстановление на простой.
//! Кто вызывает: core/engine.rs (run — задача при старте ядра), core/tick_sched.rs (tick, pass), core/cand_cap.rs
//! (calc_begun, calc_done), core/signal_timeout_log.rs (dirs), tests/core_calc_pulse_582.rs (Pulse).
//! От чего зависит: core/{calc_pulse_rules, calc_pulse_text, cycle_pulse, signal_deadline, evaluate_order, engine}.rs,
//! gateway/{cpu_budget, wait_board}.rs, settings (подписка на изменения), storage/journal.
//! Настройки: profit.calc_stall_alert_s; profit.calc_timeout_ms (T, через evaluate_order::limit).

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::broadcast::error::RecvError;

use crate::gateway::cpu_budget::{self, CpuSnap};
use crate::gateway::wait_board::{self, QueueSnap};
use crate::settings::read::At;

pub use super::calc_pulse_rules::{Hit, fire, judge};
use super::cycle_pulse::{self, CycleSnap};
use super::engine::Core;

/// Окно сторожа, секунды.
pub const SETTING: &str = "profit.calc_stall_alert_s";

static TICKS: AtomicU64 = AtomicU64::new(0);
static PASS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static CALC: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static DIRS: LazyLock<Mutex<BTreeMap<String, [u64; 2]>>> = LazyLock::new(Default::default);
/// Н3: монеты с отложенными направлениями по площадке с прошлого снимка (снимок забирает и очищает).
static LATE_COINS: LazyLock<Mutex<BTreeMap<String, BTreeSet<String>>>> = LazyLock::new(Default::default);

/// Замок счётчиков направлений. Ошибок нет.
fn dirs_lock() -> MutexGuard<'static, BTreeMap<String, [u64; 2]>> {
    DIRS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Тик монеты (tick_sched.rs). Ошибок нет.
pub fn tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

/// Пересчёт монеты со счётом «начат / кончен». Принимает: пересчёт. Возвращает: его итог. Ошибок нет.
pub async fn pass<F: Future>(work: F) -> F::Output {
    PASS[0].fetch_add(1, Ordering::Relaxed);
    let out = work.await;
    PASS[1].fetch_add(1, Ordering::Relaxed);
    out
}

/// Расчёт кандидата начат (cand_cap.rs). Ошибок нет.
pub fn calc_begun() {
    CALC[0].fetch_add(1, Ordering::Relaxed);
}

/// Расчёт кандидата кончен (cand_cap.rs). Ошибок нет.
pub fn calc_done() {
    CALC[1].fetch_add(1, Ordering::Relaxed);
}

/// Итог прохода монеты по площадкам: монета, посчитано, отложено по сроку (не начато, срезано). Ошибок нет.
pub fn dirs(coin: &str, ready: &BTreeMap<String, usize>, late: &BTreeMap<String, (usize, usize)>) {
    if !late.is_empty() {
        let mut c = LATE_COINS.lock().unwrap_or_else(|p| p.into_inner());
        for v in late.keys() {
            c.entry(v.clone()).or_default().insert(coin.to_string());
        }
    }
    let mut m = dirs_lock();
    for (v, n) in ready {
        m.entry(v.clone()).or_default()[0] += *n as u64;
    }
    for (v, (a, b)) in late {
        m.entry(v.clone()).or_default()[1] += (*a + *b) as u64;
    }
}

/// Снимок для правил: счётчики с запуска и текущее состояние ожиданий.
#[derive(Debug, Clone, Default)]
pub struct Pulse {
    pub ticks: u64,
    /// Пересчёты монет: (начато, кончено).
    pub passes: (u64, u64),
    /// Расчёты кандидатов: (начато, кончено).
    pub calcs: (u64, u64),
    /// Площадка → [посчитано направлений, отложено по сроку].
    pub dirs: BTreeMap<String, [u64; 2]>,
    /// Н3: площадка → разных монет с отложенными с прошлого снимка.
    pub late_coins: BTreeMap<String, usize>,
    pub cycles: Vec<(String, CycleSnap)>,
    /// Живых отвязанных котировок DEX и возраст старейшей (Н19, Н20).
    pub detached: (usize, Option<Duration>),
    pub queues: Vec<(String, QueueSnap)>,
    pub cpu: CpuSnap,
}

/// Снимок сейчас. Ошибок нет.
pub fn snapshot() -> Pulse {
    let ld = |a: &AtomicU64| a.load(Ordering::Relaxed);
    Pulse {
        ticks: ld(&TICKS),
        passes: (ld(&PASS[0]), ld(&PASS[1])),
        calcs: (ld(&CALC[0]), ld(&CALC[1])),
        dirs: dirs_lock().clone(),
        late_coins: std::mem::take(&mut *LATE_COINS.lock().unwrap_or_else(|p| p.into_inner()))
            .into_iter()
            .map(|(v, c)| (v, c.len()))
            .collect(),
        cycles: cycle_pulse::snapshot(),
        detached: super::signal_deadline::detached(),
        queues: wait_board::snapshots(),
        cpu: cpu_budget::snapshot(),
    }
}

/// Окно N (profit.calc_stall_alert_s > 0). None — не задана: сторожа нет. Ошибок нет.
pub fn window(core: &Core) -> Option<Duration> {
    let s = &core.inner.deps.settings;
    s.integer(SETTING, At::default()).ok().filter(|v| *v > 0).map(Duration::from_secs)
}

/// Задача сторожа (см. шапку). Работает, пока жив канал настроек. Ошибок нет.
pub async fn run(core: Core) {
    // Подписка — до чтения: изменение между чтением и ожиданием не теряется.
    let mut rx = core.inner.deps.settings.subscribe();
    let mut prev = snapshot();
    let mut since = Instant::now();
    let mut stalled: Option<Instant> = None;
    let mut before: Vec<Hit> = vec![];
    let mut warned: Option<(Duration, Option<Duration>)> = None;
    loop {
        let Some(n) = window(&core) else {
            match rx.recv().await {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
            (prev, since) = (snapshot(), Instant::now());
            continue;
        };
        let t = super::evaluate_order::limit(&core);
        if warned != Some((n, t)) {
            warned = Some((n, t));
            super::calc_pulse_text::check_rule(&core, n, t).await;
        }
        tokio::select! {
            // Срок — от начала окна: смена любой настройки его не сдвигает.
            _ = tokio::time::sleep_until((since + n).into()) => {
                let cur = snapshot();
                let raw = judge(&prev, &cur, n, t.unwrap_or(n));
                // Н3: R4 и R5 — только подтверждённые (две монеты или два окна подряд).
                let hits = fire(&raw, &before, &cur);
                super::calc_pulse_text::step(&core, &mut stalled, &hits, (&prev, &cur), n).await;
                before = raw;
                (prev, since) = (cur, Instant::now());
            }
            r = rx.recv() => {
                if let Err(RecvError::Closed) = r {
                    return;
                }
            }
        }
    }
}
