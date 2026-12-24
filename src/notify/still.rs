//! Файл: notify/still.rs
//! Что делает: решение 641 — уведомление, которое перед самой отправкой проверяется ещё раз. Задание могло ждать своей очереди,
//! темпа чата (notify.chat_min_interval_ms) или паузы 429 минуты, а повод за это время исчезнуть. deliver зовёт gone после
//! ожидания темпа и перед каждой попыткой: повода нет — сообщение не уходит. sent отмечает доставку: не ушло — вызывающий знает
//! и может сказать снова. У прочих уведомлений проверки нет, для них ничего не меняется.
//! Кто вызывает: core/low_gas.rs (later, own), notify/dispatch.rs (gone, sent).
//! От чего зависит: tokio (task_local), notify/{dispatch, dispatch_queue, alert_card}.rs. Настройки: нет.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::alert_card::Snap;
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

/// Снимает у вызывающего отметку «сказано», если сообщение не ушло, — в том числе когда задание выброшено: очередь полна
/// (notify.queue_max), рантайм остановлен (641-2).
struct Undo<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Undo<F> {
    /// Сообщение ушло: снимать отметку не надо. Берёт стража целиком — он живёт в задании до этого места.
    fn done(mut self) {
        self.0 = None;
    }
}

impl<F: FnOnce()> Drop for Undo<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

/// Уведомление с проверкой — в очередь (notify/queue.rs). Принимает: отправителя, код, площадку, текст, проверку, `undo` — что
/// сделать, если не ушло; может сработать до возврата, поэтому вызывать без замка, который он берёт. Ошибок нет.
pub fn later(n: &Notifier, code: &'static str, venue: &str, text: String, check: Check, undo: impl FnOnce() + Send + 'static) {
    let (own, v, undo) = (n.clone(), venue.to_string(), Undo(Some(undo)));
    n.later(code, Some(venue), Snap::default(), async move {
        if deliver(&own, code, &v, &text, check).await {
            undo.done();
        }
    });
}

/// Отправка с проверкой (внутри задания очереди). Принимает: отправителя, код, площадку, текст, проверку. Возвращает: ушло ли.
/// Ошибок нет: причины — в журнал, как у deliver.
async fn deliver(n: &Notifier, code: &str, venue: &str, text: &str, check: Check) -> bool {
    let m = Arc::new(Mark { check, sent: AtomicBool::new(false) });
    MARK.scope(m.clone(), n.deliver(code, Some(venue), text, None)).await;
    m.sent.load(Ordering::Acquire)
}
