//! Файл: core/signal_deadline.rs
//! Что делает: решение 582 (часть D) — срок пересчёта монеты для котировок DEX сигнала. Проход монеты (evaluate.rs через
//! evaluate_order.rs) ставит срок started + profit.calc_timeout_ms на задачу (task_local CTL). Котировка DEX стороны
//! направления (side_quote.rs) — будущее в куче с клонами ядра и направления; срок вышел — оно НЕ бросается (C в 582
//! нет: брошенный счёт доживает, как сегодня), а уходит в tokio::spawn и доживает отвязанным; проход отмечает
//! направление «срезано» (итог прохода «отложено», evaluate_order.rs — Track, эпизод, дозревание не трогаются). Срок
//! вышел до начала котировки — котировка не начинается («поздно», направление «не начато», Н6).
//! Метка «котировка жива» (Б7-2): ключ (ядро, направление, сторона) → момент начала отвязки, в статике этого файла (не
//! в inner.rs, Н25). Метку держит страж в самой отвязанной задаче: Drop снимает её синхронно при любом конце (итог,
//! ошибка, паника, остановка рантайма). Пока метка есть, новая котировка направления не начинается (evaluate_order.rs).
//! Граница (Н19): живых отвязанных — не больше одной на (направление, сторона DEX), K = Σ направлений с DEX-стороной;
//! число и возраст старейшей — detached() для сторожа (core/calc_pulse.rs, правило R6, Н20).
//! Назначение котировки (Н22): метка quote_purpose (сигнал) переносится внутрь будущего через scope_opt — в отвязанной
//! задаче внешней метки нет; класс срочности Quote ставит адаптер внутри (как раньше).
//! Без срока (profit.calc_timeout_ms не задан) — котировка ждётся как раньше, без кучи и задач.
//! Кто вызывает: core/side_quote.rs (dex), core/evaluate_order.rs (scope, alive, owner), core/calc_pulse.rs (detached),
//! tests/core_signal_deadline_582.rs.
//! От чего зависит: core/engine.rs (Core — ключ ядра), core/types (Direction), gateway/quote_purpose.rs, tokio.
//! Настройки: нет своих (срок — profit.calc_timeout_ms, читает evaluate_order.rs).

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use tokio::time::Instant;

use crate::core::types::Direction;
use crate::gateway::quote_purpose;

use super::engine::Core;

/// Срок прохода монеты на его задаче: когда, была ли отвязка, был ли отказ «поздно».
struct Ctl {
    deadline: Instant,
    cut: AtomicBool,
    late: AtomicBool,
}

tokio::task_local! {
    static CTL: Arc<Ctl>;
}

/// Что стало с котировками DEX работы под сроком.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// Срок не помешал.
    Clean,
    /// Срок вышел до начала котировки — она не начиналась.
    Late,
    /// Срок вышел во время котировки — она отвязана и доживает задачей.
    Detached,
}

/// Ключ метки: (ядро, направление, покупка ли сторона DEX).
type LabelKey = (usize, Direction, bool);

/// Живые отвязанные котировки: ключ → момент отвязки.
static LABELS: LazyLock<Mutex<HashMap<LabelKey, Instant>>> = LazyLock::new(Default::default);

/// Замок меток (отравленный — данные как есть). Ошибок нет.
fn labels() -> MutexGuard<'static, HashMap<LabelKey, Instant>> {
    LABELS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Ключ ядра для статиков (адрес общего состояния; живёт, пока живо ядро — отвязанная задача держит его клон).
/// Ошибок нет.
pub fn owner(core: &Core) -> usize {
    Arc::as_ptr(&core.inner) as usize
}

/// Страж метки: ставит её при создании, снимает при Drop.
struct Label(LabelKey);

impl Label {
    fn new(key: LabelKey) -> Self {
        labels().insert(key.clone(), Instant::now());
        Label(key)
    }
}

impl Drop for Label {
    fn drop(&mut self) {
        labels().remove(&self.0);
    }
}

/// Жива ли отвязанная котировка направления (любая сторона). Принимает: ключ ядра, направление. Ошибок нет.
pub fn alive(owner: usize, dir: &Direction) -> bool {
    let m = labels();
    [true, false].iter().any(|b| m.contains_key(&(owner, dir.clone(), *b)))
}

/// Число живых отвязанных котировок (все ядра процесса) и возраст старейшей. Ошибок нет.
pub fn detached() -> (usize, Option<Duration>) {
    let m = labels();
    let now = Instant::now();
    (m.len(), m.values().map(|t| now.saturating_duration_since(*t)).max())
}

/// Работа прохода направления под сроком. Принимает: срок (None — без срока: работа как есть), работу.
/// Возвращает: её итог и что стало с котировками DEX внутри. Ошибок нет.
pub async fn scope<F: Future>(deadline: Option<Instant>, work: F) -> (F::Output, Cut) {
    let Some(deadline) = deadline else {
        return (work.await, Cut::Clean);
    };
    let ctl = Arc::new(Ctl { deadline, cut: AtomicBool::new(false), late: AtomicBool::new(false) });
    let out = CTL.scope(ctl.clone(), work).await;
    let cut = if ctl.cut.load(Ordering::Acquire) {
        Cut::Detached
    } else if ctl.late.load(Ordering::Acquire) {
        Cut::Late
    } else {
        Cut::Clean
    };
    (out, cut)
}

/// Котировка DEX стороны под сроком прохода (см. шапку). Принимает: ключ ядра, направление, покупка ли сторона DEX,
/// работу (будущее с клонами — живёт само), флаг «отвязана» (работа читает его на конце: память только при тех же
/// входах), итог для отказа по сроку. Возвращает: итог работы или `over()` (срок вышел: до начала — «поздно», во время —
/// отвязана). Ошибок нет.
pub async fn dex<T, F, O>(owner: usize, dir: &Direction, buy: bool, work: F, cut: Arc<AtomicBool>, over: O) -> T
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
    O: FnOnce() -> T + Send,
{
    let Ok(ctl) = CTL.try_with(Arc::clone) else {
        return work.await;
    };
    if Instant::now() >= ctl.deadline {
        ctl.late.store(true, Ordering::Release);
        return over();
    }
    // Н22: назначение котировки — внутрь будущего (в отвязанной задаче внешней метки нет).
    let mut work = Box::pin(quote_purpose::scope_opt(quote_purpose::current(), work));
    tokio::select! {
        out = &mut work => out,
        _ = tokio::time::sleep_until(ctl.deadline) => {
            cut.store(true, Ordering::Release);
            ctl.cut.store(true, Ordering::Release);
            // Метка — до запуска задачи: следующий проход её уже видит.
            let label = Label::new((owner, dir.clone(), buy));
            tokio::spawn(async move {
                let _label = label;
                let _ = work.await;
            });
            over()
        }
    }
}
