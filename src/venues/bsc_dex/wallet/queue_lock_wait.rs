//! Файл: venues/bsc_dex/wallet/queue_lock_wait.rs
//! Что делает: решение 502 (инцидент KOR 06.12.2026: продажа Base молча ждала замок очереди кошелька 30+ минут, пока
//! его держала задача «approve заранее» классом Background) — ожидание замка очереди кошелька (wallet/nonce.rs acquire)
//! не немое:
//! - ждёт дольше send.queue_max_wait_s площадки — строка журнала wallet.queue_lock_wait (кто ждёт: класс, операция,
//!   сделка; кто держит: последний взявший место — операция, сделка, класс, с какого времени);
//! - ждущий класса Trade (путь сделки) дальше не ждёт: отказ QueueHalted «не отправлено» (транзакция не подписана) —
//!   ядро разбирает его как остановленную очередь (core/queue_wait.rs: ожидание до send.queue_max_wait_s, последняя
//!   попытка, затем режим застрявшей монеты / алерт человеку). Двойной продажи нет: ничего не отправлено, задача
//!   продажи сама получает отказ и идёт штатным путём.
//! - прочие классы ждут дальше, как раньше (только строка журнала).
//!
//! send.queue_max_wait_s не задана — ожидание как раньше, без срока (у такой площадки нет и отправки: SendCfg).
//! Кто вызывает: wallet/nonce.rs (Nonces::acquire_as).
//! От чего зависит: ctx.rs (настройка, журнал), gateway/urgency.rs (класс ждущего), tokio.
//! Настройки: send.queue_max_wait_s (чтение; своих нет).

use std::future::Future;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::urgency::{self, Urgency};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;

/// Кто последним взял место в очереди: подпись и время. None — места ещё не брали.
pub type Holder = Arc<StdMutex<Option<(String, DateTime<Utc>)>>>;

/// Подпись взявшего/ждущего: операция, сделка, класс срочности. Принимает: операцию и ID сделки (пусто — не указаны).
/// Возвращает: строку. Ошибок нет.
pub fn label(op: &str, deal: &str) -> String {
    let op = if op.is_empty() { "операция не указана" } else { op };
    let deal = if deal.is_empty() { "без сделки".to_string() } else { format!("сделка {deal}") };
    format!("{op}, {deal}, класс {:?}", urgency::current())
}

/// Что делает: ждёт замок `lock` (шапка). Принимает: окружение, будущее замка, подпись ждущего, кто держит.
/// Возвращает: результат замка. Ошибки: QueueHalted — ждущий Trade не дождался за send.queue_max_wait_s (не
/// подписано, не отправлено; кто держит — в тексте).
pub async fn wait<F: Future>(ctx: &Ctx, lock: F, me: &str, holder: &Holder) -> GatewayResult<F::Output> {
    let Ok(max_s) = ctx.int("send.queue_max_wait_s") else {
        return Ok(lock.await);
    };
    tokio::pin!(lock);
    if let Ok(g) = tokio::time::timeout(Duration::from_secs(max_s), lock.as_mut()).await {
        return Ok(g);
    }
    let held = match holder.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        Some((who, since)) => format!("{who}, держит с {}", since.format("%H:%M:%S%.3f UTC")),
        None => "место не брали после запуска (держит трекер транзакции)".to_string(),
    };
    let trade = urgency::current() == Urgency::Trade;
    let text = format!(
        "замок очереди кошелька не получен за send.queue_max_wait_s = {max_s} с: ждёт {me}; держит {held}{}",
        if trade { " — ждущий пути сделки получает отказ «не отправлено» (решение 502)" } else { " — ждём дальше" }
    );
    ctx.log(Level::Warn, "wallet.queue_lock_wait", text.clone(), None).await;
    if trade {
        return Err(ctx.err(ErrorCode::QueueHalted, format!("Не отправлено — {text}")));
    }
    Ok(lock.await)
}
