//! Файл: venues/bsc_dex/wallet/nonce.rs
//! Что делает: строгая очередь транзакций кошелька бота (решение 45): в каждый момент в работе только одна
//! транзакция — от подписи до момента, когда её nonce занят в блоке (её самой, отменой или чужой транзакцией).
//! Очередь не освобождается раньше: ни ошибка чтения квитанции, ни «не попала», ни отмена вызывающего (сделка
//! прервана) — место держит задача трекера (exec/txs.rs), пока nonce не занят.
//! Исход не установлен (лимиты отмены, время ожидания send.queue_max_wait_s, nonce не перечитан) — очередь
//! «остановлена до ручной проверки»: новые транзакции не берутся, пока человек не снимет её (release, кнопка
//! «Снять очередь после ручной проверки»). Состояние — WalletQueueState (экран, уведомления).
//! Решение 496: смена состояния удержанием (Hold: занята, свободна, остановлена — в том числе бронь без события) будит
//! задачу кошелька wallet/queue_watch.rs (Nonces::changed); состояние, о котором ядру уже сообщили событием
//! (send/settle.rs, resubscribe_wallets.rs), запоминается (announce / announced) — бронь, пережившая свою операцию,
//! объявляется ядру один раз.
//! Кто вызывает: exec/trade.rs, exec/trade_smart.rs, wallet/transfer.rs (место в очереди), exec/txs.rs (nonce, удержание),
//! mod.rs (wallet_queue, release_wallet_queue).
//! От чего зависит: ctx.rs, node/rpc.rs, wallet/signer.rs.
//! Настройки: узел — bsc.node_http_url; send.queue_max_wait_s — срок ожидания замка (решение 502, wallet/queue_lock_wait.rs).
//!
//! Почему так:
//! - 48 Club просит не слать с одного адреса параллельно; nonce идут строго по порядку (решение 45).
//! - «The sender is responsible for signing the transaction and using the correct nonce» —
//!   https://github.com/bnb-chain/bsc/blob/947ba1cb1ef05d4a5f71b738113a3d8b4c16f6b7/internal/ethapi/api.go#L2412-L2433
//! - Nonce = eth_getTransactionCount(адрес, "latest") — число транзакций кошелька в блоках
//!   (https://github.com/ethereum/execution-apis/blob/16caee274b0d4fb7a0316f294029adac88a75a09/src/eth/state.yaml).
//!   Следующая транзакция берёт nonce только после того, как прошлый занят в блоке (send/track.rs), поэтому
//!   «latest» всегда верен; если узел HTTP отстал и ещё не видит прошлый nonce занятым — берётся запомненный
//!   «следующий» (`next`), он не меньше.

use std::sync::{Arc, Mutex as StdMutex};

use alloy_primitives::{Address, B256, U64};
use chrono::Utc;
use serde_json::json;
use tokio::sync::{Mutex, Notify, OwnedMutexGuard};

use crate::core::types::WalletQueueState;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::rpc;
use super::queue_ref::QueueRef;
use super::{queue_store, signer};

/// Очередь кошелька: одна на кошелёк (решение 132 — parts_wallet.rs). Дешёво клонируется.
#[derive(Clone)]
pub struct Nonces {
    lock: Arc<Mutex<()>>,
    /// Наименьший nonce, который может взять следующая транзакция (прошлые заняты в блоке). None — не было отправок.
    next: Arc<StdMutex<Option<u64>>>,
    /// Состояние очереди (свободна / ждёт итога / остановлена до ручной проверки).
    state: Arc<StdMutex<WalletQueueState>>,
    /// Прочитано ли состояние из SQLite после запуска (wallet/queue_store.rs).
    restored: Arc<Mutex<bool>>,
    /// Решение 496: смена состояния удержанием — будит wallet/queue_watch.rs.
    changed: Arc<Notify>,
    /// Решение 496: последнее состояние, о котором ядру сообщили событием WalletQueue.
    announced: Arc<StdMutex<Option<WalletQueueState>>>,
    /// Решение 497 (E1): память застревания кошелька (wallet/queue_stall.rs).
    stall: super::queue_stall::StallSlot,
    /// Решение 502: кто последним взял место (операция, сделка, класс, время) — для строки ожидания замка.
    holder: super::queue_lock_wait::Holder,
}

impl Default for Nonces {
    fn default() -> Self {
        Self {
            lock: Arc::default(),
            next: Arc::default(),
            state: Arc::new(StdMutex::new(WalletQueueState::Free)),
            restored: Arc::default(),
            changed: Arc::default(),
            announced: Arc::default(),
            stall: Arc::default(),
            holder: Arc::default(),
        }
    }
}

/// Место в очереди: пока живо оно или хотя бы одно удержание (`hold`), другие транзакции кошелька ждут.
pub struct Slot {
    guard: Arc<OwnedMutexGuard<()>>,
    /// Замок очереди (ревью t193 М6: самоснятие по квитанции берёт его на время записи «свободна»).
    lock: Arc<Mutex<()>>,
    next: Arc<StdMutex<Option<u64>>>,
    state: Arc<StdMutex<WalletQueueState>>,
    changed: Arc<Notify>,
    announced: Arc<StdMutex<Option<WalletQueueState>>>,
    /// Решение 497 (E1): память застревания кошелька (wallet/queue_stall.rs).
    stall: super::queue_stall::StallSlot,
    /// Адрес кошелька.
    pub from: Address,
}

/// Удержание очереди задачей трекера: очередь свободна, только когда удержаний и самого места не осталось.
#[derive(Clone)]
pub struct Hold {
    _guard: Arc<OwnedMutexGuard<()>>,
    lock: Arc<Mutex<()>>,
    next: Arc<StdMutex<Option<u64>>>,
    state: Arc<StdMutex<WalletQueueState>>,
    changed: Arc<Notify>,
    announced: Arc<StdMutex<Option<WalletQueueState>>>,
    /// Решение 497 (E1): память застревания кошелька (wallet/queue_stall.rs).
    stall: super::queue_stall::StallSlot,
}

/// Причина остановки очереди (None — не остановлена). Ошибок нет.
pub fn halted_reason(st: &WalletQueueState) -> Option<String> {
    match st {
        WalletQueueState::Halted { reason, .. } => Some(reason.clone()),
        _ => None,
    }
}

impl Nonces {
    /// Решение 408 (9б): ссылка на состояние без замка. Ошибок нет.
    pub fn queue_ref(&self) -> QueueRef {
        QueueRef::new(self.lock.clone(), self.next.clone(), self.state.clone(), self.stall.clone())
    }

    /// Встаёт в очередь (ждёт, пока прошлая транзакция кошелька займёт свой nonce в блоке).
    /// Возвращает: Slot. Ошибки: QueueHalted — очередь остановлена до ручной проверки (причина в тексте; транзакция не
    /// подписана и не отправлена — решение 231, дополнение: не «исход неизвестен», а окончательно «не отправлено»);
    /// ключ кошелька (SecretsLocked, NotConfigured); NotConfigured — счёт не выбран (решение 132: без счёта не отправляем).
    /// Решение 622 (К25): в рабочем коде — только обмен KyberSwap (venue.rs trade_logs: тело под сторожем 579, поэтому
    /// подпись здесь, без номера сделки); остальные места — acquire_as с операцией и сделкой (tests/queue_sign_622.rs).
    pub async fn acquire(&self, ctx: &Ctx) -> GatewayResult<Slot> {
        self.acquire_as(ctx, "обмен KyberSwap", "").await
    }

    /// Решение 502: как acquire, с подписью операции и ID сделки (пусто — не указаны) для строки ожидания замка
    /// (wallet/queue_lock_wait.rs). Ошибки: как acquire; QueueHalted — ждущий класса Trade не получил замок за
    /// send.queue_max_wait_s (не подписано, не отправлено; кто держит — в тексте).
    pub async fn acquire_as(&self, ctx: &Ctx, op: &str, deal: &str) -> GatewayResult<Slot> {
        ctx.bound()?;
        let me = super::queue_lock_wait::label(op, deal);
        let lock = self.lock.clone().lock_owned();
        let guard = super::queue_lock_wait::wait(ctx, lock, &me, &self.holder).await?;
        *self.holder.lock().unwrap_or_else(|p| p.into_inner()) = Some((me, Utc::now()));
        self.restore(ctx).await;
        self.not_halted(ctx)?;
        let from = signer::address(ctx)?;
        Ok(Slot {
            guard: Arc::new(guard),
            lock: self.lock.clone(),
            next: self.next.clone(),
            state: self.state.clone(),
            changed: self.changed.clone(),
            announced: self.announced.clone(),
            stall: self.stall.clone(),
            from,
        })
    }

    /// Один раз после запуска читает состояние из SQLite (wallet/queue_store.rs); не прочитано — очередь
    /// остановлена до ручной проверки (лучше стоять, чем отправить второй раз). Ошибок нет.
    pub async fn restore(&self, ctx: &Ctx) {
        let mut done = self.restored.lock().await;
        if *done {
            return;
        }
        *done = true;
        let st = match queue_store::load(ctx).await {
            Ok(Some(s)) => s,
            Ok(None) => return,
            Err(e) => WalletQueueState::Halted {
                reason: format!("состояние очереди после запуска не прочитано из SQLite: {e}"),
                nonce: None,
                hash: None,
                since: Utc::now(),
            },
        };
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = st;
    }

    /// Решение 500 (Р21 п. 1): очередь не остановлена — Ok; остановлена — ошибка QueueHalted (транзакция не подписана и
    /// не отправлена). Зовут acquire и начало сделки (exec/trade.rs: попытка при остановленной очереди к узлу не ходит).
    /// Принимает: окружение. Ошибки: QueueHalted с причиной остановки.
    pub fn not_halted(&self, ctx: &Ctx) -> GatewayResult<()> {
        match halted_reason(&self.state()) {
            Some(reason) => Err(ctx.err(
                ErrorCode::QueueHalted,
                format!("Не отправлено — очередь кошелька остановлена до ручной проверки: {reason}"),
            )),
            None => Ok(()),
        }
    }

    /// Состояние очереди. Ошибок нет.
    pub fn state(&self) -> WalletQueueState {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// «Снять очередь после ручной проверки»: остановленная очередь снова свободна, запомненный nonce забыт (берётся
    /// у узла). Возвращает: новое состояние. Ошибки: Err(причина) — очередь не остановлена.
    pub fn release(&self) -> Result<WalletQueueState, String> {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !matches!(*st, WalletQueueState::Halted { .. }) {
            return Err("очередь кошелька не остановлена — снимать нечего".into());
        }
        *st = WalletQueueState::Free;
        *self.next.lock().unwrap_or_else(|p| p.into_inner()) = None;
        Ok(st.clone())
    }

    /// Решение 496: уведомление о смене состояния удержанием (для wallet/queue_watch.rs). Ошибок нет.
    pub fn changed(&self) -> Arc<Notify> {
        self.changed.clone()
    }

    /// Решение 496: ядру сообщили это состояние событием WalletQueue. Ошибок нет.
    pub fn announce(&self, s: &WalletQueueState) {
        *self.announced.lock().unwrap_or_else(|p| p.into_inner()) = Some(s.clone());
    }

    /// Решение 496: последнее состояние, о котором ядру сообщили событием (None — ещё ни о каком). Ошибок нет.
    pub fn announced(&self) -> Option<WalletQueueState> {
        self.announced
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Занята ли очередь сейчас (для интерфейса и журнала). Ошибок нет.
    pub fn busy(&self) -> bool {
        self.lock.try_lock().is_err()
    }

    /// Замок очереди и запомненный «следующий» nonce — для исполнения через KyberSwap (решение 112): свопы агрегатора
    /// идут тем же кошельком, поэтому стоят в той же очереди и берут nonce не меньше запомненного. Ошибок нет.
    pub fn shared(&self) -> (Arc<Mutex<()>>, Arc<StdMutex<Option<u64>>>) {
        (self.lock.clone(), self.next.clone())
    }
}

impl Slot {
    /// Last confirmed local next nonce, only a prediction until the normal node check.
    pub(in crate::venues::bsc_dex) fn next_hint(&self) -> Option<u64> {
        *self.next.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Nonce для следующей транзакции: eth_getTransactionCount(кошелёк, "latest"), но не меньше запомненного.
    /// Ошибки: узел (связь, ответ).
    pub async fn nonce(&self, ctx: &Ctx) -> GatewayResult<u64> {
        let n: U64 =
            rpc::call(ctx, "eth_getTransactionCount", json!([self.from, "latest"])).await?;
        let known = *self.next.lock().unwrap_or_else(|p| p.into_inner());
        Ok(known.map_or(n.to(), |k| k.max(n.to())))
    }

    /// Удержание очереди для задачи трекера. Ошибок нет.
    pub fn hold(&self) -> Hold {
        Hold {
            _guard: self.guard.clone(),
            lock: self.lock.clone(),
            next: self.next.clone(),
            state: self.state.clone(),
            changed: self.changed.clone(),
            announced: self.announced.clone(),
            stall: self.stall.clone(),
        }
    }
}

impl Hold {
    /// Решение 408 (9б): ссылка на состояние без замка (удержание очереди не продлевает). Ошибок нет.
    pub fn queue_ref(&self) -> QueueRef {
        QueueRef::new(self.lock.clone(), self.next.clone(), self.state.clone(), self.stall.clone())
    }

    /// Очередь ждёт итога транзакции. Возвращает: новое состояние. Ошибок нет.
    pub fn busy(&self, nonce: u64, hash: B256) -> WalletQueueState {
        self.set(WalletQueueState::Busy {
            nonce,
            hash,
            since: Utc::now(),
        })
    }

    /// Итог установлен — очередь свободна. Возвращает: новое состояние. Ошибок нет.
    pub fn free(&self) -> WalletQueueState {
        self.set(WalletQueueState::Free)
    }

    /// Исход не установлен — очередь остановлена до ручной проверки. Возвращает: новое состояние. Ошибок нет.
    pub fn halt(&self, reason: String, nonce: u64, hash: B256) -> WalletQueueState {
        self.set(WalletQueueState::Halted {
            reason,
            nonce: Some(nonce),
            hash: Some(hash),
            since: Utc::now(),
        })
    }

    /// Ставит состояние и будит задачу кошелька wallet/queue_watch.rs (решение 496). Ошибок нет.
    fn set(&self, s: WalletQueueState) -> WalletQueueState {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = s.clone();
        self.changed.notify_waiters();
        s
    }

    /// Решение 496: ядру сообщили это состояние событием WalletQueue (send/settle.rs). Ошибок нет.
    pub fn announce(&self, s: &WalletQueueState) {
        *self.announced.lock().unwrap_or_else(|p| p.into_inner()) = Some(s.clone());
    }

    /// Nonce занят в блоке: следующий — не меньше `next`. Ошибок нет.
    pub fn consumed(&self, next: u64) {
        let mut n = self.next.lock().unwrap_or_else(|p| p.into_inner());
        *n = Some(n.map_or(next, |k| k.max(next)));
    }
}

#[cfg(test)]
#[path = "nonce_halted_tests.rs"]
mod halted_tests;
