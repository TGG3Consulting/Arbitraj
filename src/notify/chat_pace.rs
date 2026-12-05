//! Файл: notify/chat_pace.rs
//! Что делает: темп отправки в один чат Telegram (spec-T-v9 А.2, решение 497): общая на процесс пауза чата после ответа
//! 429 (поле parameters.retry_after, ResponseParameters, https://core.telegram.org/bots/api#responseparameters) и
//! минимальный интервал между отправками в чат (notify.chat_min_interval_ms). Пауза одна на чат: её соблюдают все,
//! кто шлёт в этот чат (очередь «Общего» обеими полосами, чаты ролей). Зеркало ручного управления (А.3) пока держит
//! свою паузу (notify/mirror_send.rs) — техдолг решения 497.
//! Повтор задания при 429 (сколько раз) — notify/queue.rs retry_allowed.
//! Кто вызывает: notify/dispatch.rs (deliver), notify/dispatch_role.rs (to_role).
//! От чего зависит: tokio (time).
//! Настройки: notify.chat_min_interval_ms — читает вызывающий и передаёт числом.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Состояние чата: до какого момента пауза (429) и когда ушла последняя отправка.
#[derive(Default, Clone, Copy)]
struct Pace {
    until: Option<Instant>,
    last: Option<Instant>,
}

/// Темп по id чата.
static CHATS: LazyLock<Mutex<HashMap<String, Pace>>> = LazyLock::new(Default::default);

/// Ждёт, пока в чат можно слать: кончилась пауза 429 и прошло min_ms с прошлой отправки (None — без темпа). Отмечает
/// момент отправки. Принимает: id чата, интервал. Ошибок нет.
pub async fn wait(chat: &str, min_ms: Option<u64>) {
    loop {
        let at = {
            let mut m = CHATS.lock().unwrap_or_else(|p| p.into_inner());
            let p = m.entry(chat.to_string()).or_default();
            let now = Instant::now();
            let by_gap = min_ms.and_then(|ms| p.last.map(|l| l + Duration::from_millis(ms)));
            let at = [p.until, by_gap].into_iter().flatten().max();
            match at {
                Some(t) if t > now => t,
                _ => {
                    p.last = Some(now);
                    return;
                }
            }
        };
        tokio::time::sleep_until(at.into()).await;
    }
}

/// Telegram велел подождать secs секунд — пауза чата для всех отправителей. Принимает: id чата, секунды. Ошибок нет.
pub fn pause(chat: &str, secs: u64) {
    let until = Instant::now() + Duration::from_secs(secs);
    let mut m = CHATS.lock().unwrap_or_else(|p| p.into_inner());
    let p = m.entry(chat.to_string()).or_default();
    p.until = Some(p.until.map_or(until, |u| u.max(until)));
}
