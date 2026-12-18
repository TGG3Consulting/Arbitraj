//! Файл: venues/bsc_dex/node/receipts_follow.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд по review-2b, Б1 и Б2) — лента-последователь вселенной пулов при
//! общей ленте квитанций рынка (одна задача ленты и один опрос блоков на процесс — Б1 п. 2 проекта), но БЕЗ сцепки с
//! рынком:
//! - подписки и «соединения» вселенной живут в СВОЕЙ Feed (follower): рыночная раздача (Feed::deliver) перебирает только
//!   подписки рынка — ни одной лишней сверки и выделения до них (Б2); снятие «сброса» рынка (release_if_settled /
//!   release_if_resynced — старые и не перечитавшие «соединения») пачки вселенной не держат (Б1);
//! - рыночная лента после своей раздачи передаёт события последователю через канал (forward: логи блока — владение, без
//!   копии; пересинхрон; обрыв), раздаёт их последователю отдельная задача — вне замка ленты рынка и не на её пути;
//! - у последователя свой признак отставания (lag вселенной): пропуск блока ставит «сброс» на нём — вселенная не
//!   котирует и не выносит вердиктов по старым данным, пока ЕЁ пачки не перечитали пулы (снимают свои «соединения» —
//!   receipts_handle.rs resynced); обрыв — «сброс» последователя, пока его старые «соединения» не закрыты (снимает
//!   задача последователя — run).
//!
//! Уступка рынку по построению (суд по review-2b «Перепроверка 2», С-2б-3): блок разбирает свой поток ОС последователя
//! с политикой SCHED_IDLE (иначе nice 19 и запись в журнал) и местом яруса Background (receipts_idle.rs); признак
//! «раздача идёт» — счётчик подтверждений рыночной ленты (log_rx.rs Unread): +1 на время Feed::deliver рынка и логи,
//! не забранные читателями рынка; снимается (ноль) только когда все читатели рынка забрали блок — поток последователя
//! до этого блок не начинает (и в режиме «пауза», и на догоне); индекс «адрес → логи» — receipts_index.rs.
//! Порядок «рынок забрал блок N → последователь начал N» виден наблюдателю начал разбора (watch_starts).
//! Новый последователь той же ленты заменяет прежнего (задача прежнего кончается — её канал закрыт).
//! Кто вызывает: pools/universe_pools.rs (follower), node/receipts.rs (cut), receipts_hold.rs (request_resync),
//! receipts_step.rs и receipts_io.rs (deliver_then_follow).
//! От чего зависит: receipts.rs (Feed, Inner), receipts_hold.rs, receipts_idle.rs, log_rx.rs, events_lag.rs,
//! gateway/cpu_budget.rs, ctx.rs (журнал).
//! Настройки: cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc [система] (через cpu_budget; служба вселенной без
//! cpu.threads_max не стартует — Д2).

use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::gateway::cpu_budget::{self, Tier};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::events_lag::EventsLag;
use super::log_rx::Unread;
use super::receipts::Feed;
use super::receipts_idle::{self, Job};

/// Событие рыночной ленты для последователя.
pub enum Ev {
    /// Логи блока (уже разосланы рынку) и номер блока.
    Deliver(Vec<Value>, u64),
    /// Пропуск блока — пересинхрон (решение 77).
    Resync,
    /// Обрыв ленты (причина).
    Cut(String),
}

/// Связь ленты с последователем (поле Inner.follow). У рыночной ленты: канал последователю (None — его нет). У любой
/// ленты: счётчик подтверждений своих подписок (log_rx.rs). У последователя: наблюдатель начал разбора и политика
/// потока разбора.
#[derive(Default)]
pub struct Follow {
    tx: Mutex<Option<mpsc::UnboundedSender<Ev>>>,
    /// Логи ленты, не забранные читателями подписок, +1 на время раздачи рынку (deliver_then_follow).
    pub(super) unread: Unread,
    starts: Mutex<Option<mpsc::UnboundedSender<(u64, Instant)>>>,
    policy: OnceLock<Option<&'static str>>,
}

impl Feed {
    /// Последователь этой ленты со своим признаком отставания `lag` (см. шапку); `ctx` — настройки предела счёта
    /// (cpu.threads_max; None — без предела, как у quote/cpu.rs) и журнал (политика потока). Ошибок нет.
    pub fn follower(&self, lag: EventsLag, ctx: Option<Ctx>) -> Feed {
        let f = Feed::with_lag(lag);
        // Своей задачи ленты нет: Feed::open её не запускает; «сброс» снимает задача последователя (run).
        f.inner.started.store(true, Ordering::SeqCst);
        // Номер последнего блока — как у рынка сейчас (eth_blockNumber «соединений» вселенной до первой раздачи).
        f.inner.last.send_replace(*self.inner.last.borrow());
        let (tx, rx) = mpsc::unbounded_channel();
        *self.inner.follow.tx.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        tokio::spawn(run(f.clone(), rx, ctx, self.inner.follow.unread.clone()));
        f
    }

    /// Раздача блока рынку (Feed::deliver — как раньше), ЗАТЕМ передача тех же логов последователю (владение, без
    /// копии). Признак «раздача идёт» (+1 к счётчику подтверждений) стоит с входа в раздачу до передачи; дальше
    /// счётчик держат незабранные логи рынка. Возвращает: логи, подошедшие подпискам рынка. Ошибок нет.
    pub fn deliver_then_follow(&self, logs: Vec<Value>, last: u64) -> Vec<Value> {
        let u = &self.inner.follow.unread;
        u.fetch_add(1, Ordering::AcqRel);
        let any = self.deliver(&logs, last);
        self.forward(move || Ev::Deliver(logs, last));
        u.fetch_sub(1, Ordering::Release);
        any
    }

    /// Передать событие последователю, если он есть (после раздачи рынку; событие строится только при последователе).
    /// Ошибок нет.
    pub(super) fn forward(&self, ev: impl FnOnce() -> Ev) {
        let mut g = self.inner.follow.tx.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(tx) = g.as_ref()
            && tx.send(ev()).is_err()
        {
            *g = None;
        }
    }

    /// Наблюдатель начал разбора блоков последователем: (номер блока, момент начала — после подтверждения рынка).
    /// Новый наблюдатель заменяет прежнего; без наблюдателя ничего не копится. Ошибок нет.
    pub fn watch_starts(&self) -> mpsc::UnboundedReceiver<(u64, Instant)> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.inner.follow.starts.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        rx
    }

    /// Политика потока разбора последователя: Some(Some("SCHED_IDLE" | "nice 19")) — поставлена, Some(None) — не
    /// поставлена (запись в журнале), None — поток ещё не стартовал. Ошибок нет.
    pub fn idle_policy(&self) -> Option<Option<&'static str>> {
        self.inner.follow.policy.get().copied()
    }

    /// Поток разбора: политика поставлена (receipts_idle.rs). Ошибок нет.
    pub(super) fn set_policy(&self, p: Option<&'static str>) {
        let _ = self.inner.follow.policy.set(p);
    }

    /// Поток разбора начал блок `n` (рынок его забрал) — наблюдателю, если есть. Ошибок нет.
    pub(super) fn note_start(&self, n: u64) {
        let mut g = self.inner.follow.starts.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(tx) = g.as_ref()
            && tx.send((n, Instant::now())).is_err()
        {
            *g = None;
        }
    }
}

/// Раздача последователю до закрытия канала. «Сброс» последователя снимается как у рынка, но строго по причине: после
/// обрыва — когда старые «соединения» закрыты (проверка при каждом событии и раз в RECHECK, пока ждём: у последователя
/// нет своей задачи ленты, а рынок мог остановиться), после пересинхрона — когда все «соединения» перечитали пулы (и
/// receipts_handle.rs resynced). Поток разбора не запустился или упал — обрыв последователя: «сброс» стоит, вселенная
/// не котирует по старым данным. Ошибок нет.
async fn run(f: Feed, mut rx: mpsc::UnboundedReceiver<Ev>, ctx: Option<Ctx>, market: Unread) {
    let (jobs, low) = match receipts_idle::spawn(f.clone(), market) {
        Ok(x) => x,
        Err(why) => return stop(&f, ctx.as_ref(), why).await,
    };
    if let (Ok(l), Some(c)) = (low.await, ctx.as_ref())
        && let Some(why) = l.why
    {
        let p = l.policy.unwrap_or("обычная");
        let msg = format!("последователь вселенной: поток разбора с политикой «{p}» — {why}");
        c.log(Level::Warn, "venue.ws", msg, None).await;
    }
    let mut cut = false;
    let mut tick = tokio::time::interval(RECHECK);
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                None => return,
                Some(Ev::Deliver(logs, n)) => {
                    // Место яруса Background (числа — на каждый блок, настройки меняются на лету) — до передачи
                    // потоку: он держит его на время разбора блока.
                    let permit = match ctx.as_ref().and_then(|c| cpu_budget::limits(&c.settings)) {
                        Some(lim) => Some(cpu_budget::acquire(lim, Tier::Background).await),
                        None => None,
                    };
                    let (done, wait) = oneshot::channel();
                    if jobs.send(Job { logs, n, permit, done }).is_err() || wait.await.is_err() {
                        return stop(&f, ctx.as_ref(), "поток разбора последователя вселенной остановился".into()).await;
                    }
                }
                Some(Ev::Resync) => f.request_resync(),
                Some(Ev::Cut(why)) => {
                    f.reset(&why);
                    cut = true;
                }
            },
            _ = tick.tick(), if cut => {}
        }
        if cut {
            cut = !f.release_if_settled();
        } else {
            f.release_if_resynced();
        }
    }
}

/// Последователь без потока разбора: обрыв (его «соединения» видят конец, «сброс» вселенной стоит) и запись в журнал.
/// Ошибок нет.
async fn stop(f: &Feed, ctx: Option<&Ctx>, why: String) {
    f.reset(&why);
    if let Some(c) = ctx {
        c.log(Level::Error, "venue.ws", why, None).await;
    }
}

/// Шаг проверки «старые соединения закрыты» после обрыва.
const RECHECK: std::time::Duration = std::time::Duration::from_millis(100);
