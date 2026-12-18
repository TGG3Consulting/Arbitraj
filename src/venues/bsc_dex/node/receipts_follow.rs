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
//! Уступка рынку по построению (суд по review-2b, С-2б-3 и С-2б-4): блок разбирает свой поток ОС последователя с
//! политикой SCHED_IDLE (иначе nice 19 и запись в журнал) — receipts_idle.rs; признак «раздача идёт» — счёт
//! подтверждений рыночной ленты (log_rx.rs Acks): +1 на время Feed::deliver рынка и логи, не забранные читателями
//! рынка; ноль — все читатели рынка забрали блок, поток последователя до этого блок не начинает (пауза и догон).
//! Без последователя счёта нет вовсе (receipts_count.rs): deliver_then_follow = Feed::deliver, как до этапа 2б.
//! Задача последователя, сбой потока, предел ожидания — receipts_follow_run.rs.
//! Порядок «рынок забрал блок N → последователь начал N» виден наблюдателю начал разбора (watch_starts).
//! Новый последователь той же ленты заменяет прежнего (задача прежнего кончается — её канал закрыт).
//! Кто вызывает: pools/universe_pools.rs (follower), node/receipts.rs (cut), receipts_hold.rs (request_resync),
//! receipts_step.rs и receipts_io.rs (deliver_then_follow), receipts_idle.rs (note_start).
//! От чего зависит: receipts.rs (Feed, Inner), receipts_count.rs, receipts_follow_run.rs, log_rx.rs, events_lag.rs,
//! ctx.rs.
//! Настройки: через receipts_follow_run.rs — cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc [система],
//! dex_dex.follow_wait_max_ms, dex.verify_retry_s [площадка DEX].

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde_json::Value;
use tokio::sync::mpsc;

use super::super::ctx::Ctx;
use super::events_lag::EventsLag;
use super::log_rx::Unread;
use super::receipts::Feed;

/// Срок ожидания читателей рынка потоком последователя (мс; С-2б-4, С-2б-5).
pub const FOLLOW_WAIT_KEY: &str = "dex_dex.follow_wait_max_ms";

/// Срок ожидания читателей рынка (С-2б-5: без него служба вселенной не стартует — pools/universe.rs ready, и блок
/// не разбирается — receipts_follow_run.rs). Возвращает: мс. Ошибки: NotConfigured — не задана или 0.
pub fn follow_wait_ms(ctx: &Ctx) -> crate::gateway::errors::GatewayResult<u64> {
    match ctx.int(FOLLOW_WAIT_KEY)? {
        0 => Err(ctx.not_set(FOLLOW_WAIT_KEY, format!("{FOLLOW_WAIT_KEY} должна быть больше нуля"))),
        ms => Ok(ms),
    }
}

/// Событие рыночной ленты для последователя.
pub enum Ev {
    /// Логи блока (уже разосланы рынку) и номер блока.
    Deliver(Vec<Value>, u64),
    /// Пропуск блока — пересинхрон (решение 77).
    Resync,
    /// Обрыв ленты (причина).
    Cut(String),
}

/// Связь ленты с последователем (поле Inner.follow). У рыночной ленты: канал последователю (None — его нет), признак
/// «последователь есть» (счёт включён) и счёт подтверждений. У последователя: наблюдатель начал разбора и политика
/// потока разбора.
#[derive(Default)]
pub struct Follow {
    tx: Mutex<Option<mpsc::UnboundedSender<Ev>>>,
    /// Счёт подтверждений включён (зеркало State.counting для deliver_then_follow — receipts_count.rs).
    pub(super) on: AtomicBool,
    /// Логи ленты, не забранные читателями подписок со счётом, +1 на время раздачи рынку.
    pub(super) acks: Unread,
    starts: Mutex<Option<mpsc::UnboundedSender<(u64, Instant)>>>,
    policy: Mutex<Option<Option<&'static str>>>,
}

impl Feed {
    /// Последователь этой ленты со своим признаком отставания `lag` (см. шапку); `ctx` — настройки (предел счёта,
    /// срок ожидания, пауза пересоздания) и журнал. Ошибок нет.
    pub fn follower(&self, lag: EventsLag, ctx: Ctx) -> Feed {
        let f = Feed::with_lag(lag);
        // Своей задачи ленты нет: Feed::open её не запускает; «сброс» снимает задача последователя.
        f.inner.started.store(true, Ordering::SeqCst);
        let (tx, rx) = mpsc::unbounded_channel();
        {
            // Порядок замков: канал последователя, затем лента (как в forward) — счёт включён до первой передачи. Номер
            // последнего блока (eth_blockNumber «соединений» вселенной до первой раздачи) — рынка, под тем же замком
            // ленты, что включение счёта (С-2б-6 П6): блок после него придёт последователю (deliver_then_follow).
            let mut g = self.inner.follow.tx.lock().unwrap_or_else(|p| p.into_inner());
            f.inner.last.send_replace(self.set_counting(true));
            *g = Some(tx);
        }
        tokio::spawn(super::receipts_follow_run::run(f.clone(), rx, ctx, self.inner.follow.acks.clone()));
        f
    }

    /// Раздача блока рынку (Feed::deliver — как раньше), ЗАТЕМ передача тех же логов последователю (владение, без
    /// копии). Признак «раздача идёт» (+1 к счёту) стоит с входа в раздачу до передачи; дальше счёт держат
    /// незабранные логи рынка. Без последователя — только Feed::deliver. Возвращает: логи, подошедшие подпискам рынка.
    /// Ошибок нет.
    pub fn deliver_then_follow(&self, logs: Vec<Value>, last: u64) -> Vec<Value> {
        if !self.inner.follow.on.load(Ordering::SeqCst) {
            let any = self.deliver(&logs, last);
            // С-2б-6 П6: последователь включился во время раздачи (его номер взят под тем же замком ленты — до этого
            // блока) — блок передаётся и ему, иначе пачки вселенной его потеряли бы. Без последователя — одна загрузка.
            if self.inner.follow.on.load(Ordering::SeqCst) {
                self.forward(move || Ev::Deliver(logs, last));
            }
            return any;
        }
        let a = &self.inner.follow.acks;
        a.add(1);
        let any = self.deliver(&logs, last);
        self.forward(move || Ev::Deliver(logs, last));
        a.sub(1);
        any
    }

    /// Передать событие последователю, если он есть (после раздачи рынку; событие строится только при последователе).
    /// Задача последователя кончилась — связь снимается и счёт выключается (receipts_count.rs). Ошибок нет.
    pub(super) fn forward(&self, ev: impl FnOnce() -> Ev) {
        let mut g = self.inner.follow.tx.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(tx) = g.as_ref()
            && tx.send(ev()).is_err()
        {
            *g = None;
            self.set_counting(false);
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
        *self.inner.follow.policy.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Поток разбора запущен с политикой `p` (receipts_follow_run.rs). Ошибок нет.
    pub(super) fn set_policy(&self, p: Option<&'static str>) {
        *self.inner.follow.policy.lock().unwrap_or_else(|p| p.into_inner()) = Some(p);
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
