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
//! Уступка рынку по построению (суд «Перепроверка 2б» (б)): разбор блока последователем — место яруса Background
//! предела счёта (cpu_budget), отдельный поток, не рабочие потоки tokio задачи ленты рынка (yielding), ожидание конца
//! раздачи рынку перед каждым куском подписок и индекс «адрес → логи» (receipts_index.rs).
//! Новый последователь той же ленты заменяет прежнего (задача прежнего кончается — её канал закрыт).
//! Кто вызывает: pools/universe_pools.rs (follower), node/receipts.rs (cut), receipts_hold.rs (request_resync),
//! receipts_step.rs и receipts_io.rs (deliver_then_follow).
//! От чего зависит: receipts.rs (Feed, Inner), receipts_hold.rs, receipts_index.rs, events_lag.rs, gateway/cpu_budget.rs.
//! Настройки: cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc [система] (через cpu_budget; служба вселенной без
//! cpu.threads_max не стартует — Д2).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use tokio::sync::mpsc;

use crate::gateway::cpu_budget::{self, Tier};
use crate::settings::store::Store;

use super::events_lag::EventsLag;
use super::receipts::Feed;

/// Событие рыночной ленты для последователя.
pub enum Ev {
    /// Логи блока (уже разосланы рынку) и номер блока.
    Deliver(Vec<Value>, u64),
    /// Пропуск блока — пересинхрон (решение 77).
    Resync,
    /// Обрыв ленты (причина).
    Cut(String),
}

/// Связь рыночной ленты с последователем (поле Inner.follow): канал (None — последователя нет) и признак «идёт
/// раздача рынку» (последователь ждёт его снятия — receipts_index.rs).
#[derive(Default)]
pub struct Follow {
    tx: std::sync::Mutex<Option<mpsc::UnboundedSender<Ev>>>,
    busy: Arc<AtomicBool>,
}

impl Feed {
    /// Последователь этой ленты со своим признаком отставания `lag` (см. шапку); `budget` — настройки предела счёта
    /// (cpu.threads_max; None — без предела, как у quote/cpu.rs). Ошибок нет.
    pub fn follower(&self, lag: EventsLag, budget: Option<Store>) -> Feed {
        let f = Feed::with_lag(lag);
        // Своей задачи ленты нет: Feed::open её не запускает; «сброс» снимает задача последователя (run).
        f.inner.started.store(true, Ordering::SeqCst);
        // Номер последнего блока — как у рынка сейчас (eth_blockNumber «соединений» вселенной до первой раздачи).
        f.inner.last.send_replace(*self.inner.last.borrow());
        let (tx, rx) = mpsc::unbounded_channel();
        *self.inner.follow.tx.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        tokio::spawn(run(f.clone(), rx, budget, self.inner.follow.busy.clone()));
        f
    }

    /// Раздача блока рынку (Feed::deliver — как раньше), ЗАТЕМ передача тех же логов последователю (владение, без
    /// копии). Возвращает: логи, подошедшие подпискам рынка. Ошибок нет.
    pub fn deliver_then_follow(&self, logs: Vec<Value>, last: u64) -> Vec<Value> {
        // Признак «идёт раздача рынку» — две атомарные записи, без замков и выделений (последователь не разбирает блок,
        // пока он стоит).
        self.inner.follow.busy.store(true, Ordering::Release);
        let any = self.deliver(&logs, last);
        self.inner.follow.busy.store(false, Ordering::Release);
        self.forward(move || Ev::Deliver(logs, last));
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
}

/// Раздача последователю до закрытия канала. «Сброс» последователя снимается как у рынка, но строго по причине: после
/// обрыва — когда старые «соединения» закрыты (проверка при каждом событии и раз в RECHECK, пока ждём: у последователя
/// нет своей задачи ленты, а рынок мог остановиться), после пересинхрона — когда все «соединения» перечитали пулы (и
/// receipts_handle.rs resynced). Ошибок нет.
async fn run(f: Feed, mut rx: mpsc::UnboundedReceiver<Ev>, budget: Option<Store>, busy: Arc<AtomicBool>) {
    let mut cut = false;
    let mut tick = tokio::time::interval(RECHECK);
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                None => return,
                Some(Ev::Deliver(logs, n)) => yielding(&f, logs, n, budget.as_ref(), &busy).await,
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

/// Раздача блока последователю, УСТУПАЯ рынку по построению (суд «Перепроверка 2б» (б)): место счёта яруса
/// Background (gateway/cpu_budget.rs — после пути сделки и расчёта кандидатов; при cpu.threads_max места резервов
/// deal/calc ему недоступны) и отдельный поток (spawn_blocking) — разбор логов вселенной (сверки фильтров,
/// to_raw_value) не идёт на рабочих потоках tokio, где живёт задача ленты рынка. Ошибок нет (поток упал — блок
/// вселенной потерян: её пачки увидят разрыв и перечитают пулы по пересинхрону/обрыву, как у рынка).
async fn yielding(f: &Feed, logs: Vec<Value>, n: u64, budget: Option<&Store>, busy: &Arc<AtomicBool>) {
    let permit = match budget.and_then(cpu_budget::limits) {
        Some(lim) => Some(cpu_budget::acquire(lim, Tier::Background).await),
        None => None,
    };
    let (g, busy) = (f.clone(), busy.clone());
    let _ = tokio::task::spawn_blocking(move || {
        let _held = permit;
        g.deliver_indexed(&logs, n, &busy);
    })
    .await;
}

/// Шаг проверки «старые соединения закрыты» после обрыва.
const RECHECK: std::time::Duration = std::time::Duration::from_millis(100);
