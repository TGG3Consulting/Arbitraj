//! Файл: notify/still.rs
//! Что делает: решение 641 — уведомление, которое перед самой отправкой проверяется ещё раз. Задание могло ждать своей очереди,
//! темпа чата (notify.chat_min_interval_ms) или паузы 429 минуты, а повод за это время исчезнуть. deliver зовёт gone после
//! ожидания темпа и перед каждой попыткой: повода нет — сообщение не уходит. sent отмечает доставку: не ушло — вызывающий знает
//! и может сказать снова. У прочих уведомлений проверки нет, для них ничего не меняется.
//! Кто вызывает: core/low_gas.rs (deliver, own), notify/dispatch.rs (gone, sent).
//! От чего зависит: tokio (task_local), notify/dispatch.rs. Настройки: нет.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::dispatch::Notifier;

/// Верен ли ещё повод. Ошибок нет.
pub type Check = Box<dyn Fn() -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

struct Mark {
    check: Check,
    sent: AtomicBool,
}

tokio::task_local! {
    static MARK: Arc<Mark>;
}

/// Идёт отправка уведомления с проверкой. Ошибок нет.
pub fn own() -> bool {
    MARK.try_with(|_| ()).is_ok()
}

/// Повода больше нет — не отправлять. Уведомление без проверки — всегда «нет». Ошибок нет.
pub(super) async fn gone() -> bool {
    match MARK.try_with(Arc::clone) {
        Ok(m) => !(m.check)().await,
        Err(_) => false,
    }
}

/// Telegram принял сообщение. Ошибок нет.
pub(super) fn sent() {
    let _ = MARK.try_with(|m| m.sent.store(true, Ordering::Release));
}

/// Отправка с проверкой (внутри задания очереди). Принимает: отправителя, код, площадку, текст, проверку. Возвращает: ушло ли.
/// Ошибок нет: причины — в журнал, как у deliver.
pub async fn deliver(n: &Notifier, code: &str, venue: &str, text: &str, check: Check) -> bool {
    let m = Arc::new(Mark { check, sent: AtomicBool::new(false) });
    MARK.scope(m.clone(), n.deliver(code, Some(venue), text, None)).await;
    m.sent.load(Ordering::Acquire)
}
