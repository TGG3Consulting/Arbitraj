//! Файл: gateway/cpu_budget_wake.rs
//! Что делает: решение 582 (часть B) — места потоков тяжёлого счёта (решение 336) без потерь пробуждения; вынесено из
//! gateway/cpu_budget.rs. Занято, ждущие по ярусам и последние пределы — под одним замком. relay(): старший ярус с
//! ждущими, которому хватает места по ПОСЛЕДНИМ пределам, — notify_one его сигналу после снятия замка. relay зовут:
//! Permit::drop (место освободилось), Waiting::drop (ждущий ушёл — по успеху ИЛИ по отмене: разбуженный Calc ушёл по
//! сроку — пробуждение не теряется, G1; два освобождения при одном ждущем Calc — второе дойдёт до фона, G2), take при
//! смене пределов (подняли cpu.* на лету — ждущие проверяют новые числа, G3; ожидание в цикле берёт последние пределы,
//! Н4). Пинок сторожа (kick_all) будит всех ждущих — места не выдаются (И7). Двойной выдачи нет: место берётся только
//! под замком со сравнением предела. Порядок мест и пределы — прежние (ярус сделки выше расчёта, расчёт выше фона).
//! Кто вызывает: gateway/cpu_budget.rs (take, take_spare, acquire), core/calc_pulse.rs (snapshot, kick_all),
//! tests/cpu_budget_relay_582.rs.
//! От чего зависит: gateway/cpu_budget.rs (Tier, Limits), tokio (Notify).
//! Настройки: нет (пределы приходят от cpu_budget::limits).

use std::sync::{Mutex, MutexGuard};

use tokio::sync::Notify;

use super::cpu_budget::{Limits, Tier};

/// Ярусы по номеру массивов: Deal, Calc, Background.
const TIERS: [Tier; 3] = [Tier::Deal, Tier::Calc, Tier::Background];

/// Состояние под замком.
struct Inner {
    used: usize,
    waiting: [usize; 3],
    /// Последние пределы, с которыми брали место (None — мест ещё не брали).
    last: Option<Limits>,
}

/// Места процесса и сигналы «место есть» по ярусам. Один на процесс.
struct Budget {
    inner: Mutex<Inner>,
    freed: [Notify; 3],
}

static BUDGET: Budget = Budget {
    inner: Mutex::new(Inner { used: 0, waiting: [0; 3], last: None }),
    freed: [Notify::const_new(), Notify::const_new(), Notify::const_new()],
};

/// Снимок мест для сторожа расчётов и тестов.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuSnap {
    /// Занято мест.
    pub used: usize,
    /// Ждущих по ярусам: Deal, Calc, Background.
    pub waiting: [usize; 3],
    /// Последние пределы (None — мест ещё не брали).
    pub limits: Option<Limits>,
}

/// Номер яруса в массивах. Ошибок нет.
fn ix(t: Tier) -> usize {
    match t {
        Tier::Deal => 0,
        Tier::Calc => 1,
        Tier::Background => 2,
    }
}

/// Замок (отравленный — данные как есть). Ошибок нет.
fn lock() -> MutexGuard<'static, Inner> {
    BUDGET.inner.lock().unwrap_or_else(|p| p.into_inner())
}

/// Кого будить: старший ярус с ждущими, если ему хватает места по последним пределам (предел яруса не меньше предела
/// менее важного — не может он, не может и менее важный). Ошибок нет.
fn pick(st: &Inner) -> Option<usize> {
    let lim = st.last?;
    (0..3)
        .find(|&i| st.waiting[i] > 0)
        .filter(|&i| st.used < lim.cap(TIERS[i]))
}

/// Разбудить выбранный ярус после снятия замка. Принимает: замок. Ошибок нет.
fn relay(st: MutexGuard<'static, Inner>) {
    let who = pick(&st);
    drop(st);
    if let Some(i) = who {
        BUDGET.freed[i].notify_one();
    }
}

/// Место под поток счёта. Освобождается при Drop (в том числе у брошенного расчёта — когда его поток закончил).
pub struct Permit(());

impl Drop for Permit {
    fn drop(&mut self) {
        let mut st = lock();
        st.used = st.used.saturating_sub(1);
        relay(st);
    }
}

/// Счёт ждущих яруса на время ожидания; снятие — и у ушедшего по отмене, и у взявшего место — передаёт пробуждение.
struct Waiting(usize);

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut st = lock();
        st.waiting[self.0] = st.waiting[self.0].saturating_sub(1);
        relay(st);
    }
}

/// Взять место без ожидания. Принимает: пределы (`Some` — запомнить как последние; новые числа будят ждущих), ярус.
/// Возвращает: место или None. Ошибок нет.
pub fn take(lim: Option<Limits>, t: Tier) -> Option<Permit> {
    take_locked(lock(), lim, t)
}

/// Тело take под уже взятым замком; замок снимается до побудки. Ошибок нет.
fn take_locked(mut st: MutexGuard<'static, Inner>, lim: Option<Limits>, t: Tier) -> Option<Permit> {
    let changed = lim.is_some_and(|l| st.last != Some(l));
    if lim.is_some() {
        st.last = lim;
    }
    let cap = st.last.map(|l| l.cap(t))?;
    let got = if st.used < cap {
        st.used += 1;
        Some(Permit(()))
    } else {
        None
    };
    if changed {
        relay(st);
    }
    got
}

/// Решение 615 (Н8): место фона для необязательной работы — только если места не ждёт никто важнее фона. Проверка и взятие —
/// под одним замком: ждущий, вставший между ними, места не теряет. Принимает: пределы (как у take; при ждущих важнее фона не
/// запоминаются). Возвращает: место или None. Ошибок нет.
pub fn take_spare(lim: Limits) -> Option<Permit> {
    let st = lock();
    if st.waiting[..ix(Tier::Background)].iter().any(|n| *n > 0) {
        return None;
    }
    take_locked(st, Some(lim), Tier::Background)
}

/// Взять место, дождавшись его. Принимает: пределы, ярус. Возвращает: место. Ошибок нет. Брошенное ожидание места не
/// занимает, снимается из ждущих и передаёт пробуждение (relay). Подписка на «место есть» — до проверки (enable):
/// пробуждение между проверкой и ожиданием не теряется.
pub async fn acquire(lim: Limits, t: Tier) -> Permit {
    if let Some(p) = take(Some(lim), t) {
        return p;
    }
    let i = ix(t);
    lock().waiting[i] += 1;
    let w = Waiting(i);
    loop {
        let freed = BUDGET.freed[i].notified();
        tokio::pin!(freed);
        let _ = freed.as_mut().enable();
        // Н4: в цикле — последние пределы (подняли на лету — новые числа).
        if let Some(p) = take(None, t) {
            // Сначала снять себя из ждущих, потом relay (Waiting::drop): лишнего звонка своему ярусу нет.
            drop(w);
            return p;
        }
        freed.await;
    }
}

/// Пинок сторожа расчётов (И7): все ждущие перепроверяют место; мест не выдаёт. Ошибок нет.
pub fn kick_all() {
    for n in &BUDGET.freed {
        n.notify_waiters();
    }
}

/// Снимок мест. Ошибок нет.
pub fn snapshot() -> CpuSnap {
    let st = lock();
    CpuSnap { used: st.used, waiting: st.waiting, limits: st.last }
}
