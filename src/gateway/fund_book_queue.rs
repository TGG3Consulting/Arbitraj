//! Файл: gateway/fund_book_queue.rs
//! Что делает: очередь книги денег сделки к фоновому писателю базы и к тревогам (решение 518, требование Тиграна:
//! на пути денежной операции ни одного await базы). Книга кладёт сюда последний снимок ключа (последний ver
//! побеждает) и будит писателя; ключи, ставшие «итог неизвестен», — в список тревог. Замки короткие, не вложены,
//! await под замком нет.
//! Кто вызывает: gateway/fund_book.rs (push, alert), core/fund_book_flush.rs (take, wait, put_back),
//! core/fund_book_alert.rs (take_alerts, wait_alerts).
//! От чего зависит: gateway/fund_book_types.rs, tokio::sync::Notify.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use tokio::sync::Notify;

use super::fund_book_types::{Key, Snap};

static DIRTY: LazyLock<Mutex<HashMap<Key, Snap>>> = LazyLock::new(Default::default);
static WAKE: Notify = Notify::const_new();
static ALERTS: LazyLock<Mutex<Vec<Key>>> = LazyLock::new(Default::default);
static ALERT_WAKE: Notify = Notify::const_new();

/// Кладёт снимок ключа, если в очереди нет более нового (больший ver). Принимает: ключ, снимок. Ошибок нет: замок
/// отравлен — снимок всё равно кладётся (данные очереди — только снимки, целостность не теряется).
pub fn push(key: Key, snap: Snap) {
    {
        let mut q = DIRTY.lock().unwrap_or_else(|p| p.into_inner());
        match q.get(&key) {
            Some(old) if old.ver >= snap.ver => {}
            _ => {
                q.insert(key, snap);
            }
        }
    }
    WAKE.notify_one();
}

/// Забирает всю очередь (писатель). Возвращает: снимки по ключам. Ошибок нет.
pub fn take() -> HashMap<Key, Snap> {
    std::mem::take(&mut *DIRTY.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Возвращает снимок, который не записался, — если в очереди нет более нового. Без пробуждения: повтор — по паузе
/// писателя или при следующем шаге. Ошибок нет.
pub fn put_back(key: Key, snap: Snap) {
    let mut q = DIRTY.lock().unwrap_or_else(|p| p.into_inner());
    if q.get(&key).is_none_or(|old| old.ver < snap.ver) {
        q.insert(key, snap);
    }
}

/// Есть ли незаписанные снимки. Ошибок нет.
pub fn pending() -> bool {
    !DIRTY.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
}

/// Ждёт пробуждения писателя. Ошибок нет.
pub async fn wait() {
    WAKE.notified().await
}

/// Ключ стал «итог неизвестен» (поиск не нашёл) — в список тревог. Ошибок нет.
pub fn alert(key: Key) {
    ALERTS.lock().unwrap_or_else(|p| p.into_inner()).push(key);
    ALERT_WAKE.notify_one();
}

/// Забирает список тревог. Ошибок нет.
pub fn take_alerts() -> Vec<Key> {
    std::mem::take(&mut *ALERTS.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Ждёт новой тревоги. Ошибок нет.
pub async fn wait_alerts() {
    ALERT_WAKE.notified().await
}
