//! Файл: notify/queue_alert.rs
//! Что делает: решение 497 (spec-T-v9 А.1, Р13.1, Р13.9, Р15) — алерт застревания очереди кошелька DEX send.queue_alert
//! в чат «Общий». Вход — каждое событие WalletQueue ядра (core/queue_notify.rs):
//! - событие со stall — кошелёк открыт или его строка обновлена; новое открытие — красное сообщение пачки со всеми
//!   открытыми (важная полоса) после окна склейки notify.chat_min_interval_ms (И6: открытия окна — одним сообщением),
//!   таймер повтора — заново от этого момента;
//! - событие с resolved — кошелёк закрыт: зелёное (важная полоса), разрешения одного окна склейки — одним сообщением; в ближайшем повторе его строка
//!   один раз с 🟢 в конце, затем удаляется; последний закрылся — повторов больше нет;
//! - «свободна» без resolved (итог не установлен адаптером) — кошелёк убирается без сообщения; остановка без stall
//!   алерт не открывает (её тревога — send.queue_halted, А.6);
//! - ждущий вопрос (stall.ask) — алерт не закрывается и повторяется (строка «ждёт ответа на „Продать?“»).
//!
//! Повтор — раз в notify.queue_alert_repeat_s: одно сообщение на такт со всеми открытыми, самое долгое застревание
//! сверху, полоса «повтор алерта» (notify/queue.rs push_repeat — берётся, только когда важная пуста); повтор, не
//! ушедший к следующему такту, замещается (задание само пропускает отправку — номер такта устарел). Не задана —
//! одно красное при открытии и одно зелёное при закрытии.
//! Память — на процесс (одна на бота), ключ (площадка, кошелёк).
//! Кто вызывает: core/queue_notify.rs (on_event).
//! От чего зависит: notify/queue_alert_text.rs, notify/dispatch.rs (Notifier), notify/queue.rs, core/types.
//! Настройки: notify.queue_alert_repeat_s (необязательная).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Utc;

use crate::core::types::{Stall, WalletQueue, WalletQueueState};
use crate::settings::read::At;

use super::dispatch::Notifier;
use super::queue_alert_text as text;

/// Код события каталога (notify/catalog.rs, группа «Риск»).
pub const EVENT: &str = "send.queue_alert";
/// Интервал повтора алерта, секунды.
pub const REPEAT: &str = "notify.queue_alert_repeat_s";

/// Открытый кошелёк.
struct Open {
    name: String,
    ticker: String,
    stall: Stall,
}

/// Память алерта.
#[derive(Default)]
struct St {
    open: HashMap<(String, String), Open>,
    /// Строки освободившихся — один раз в ближайшем повторе.
    greens: Vec<String>,
    /// Таймер повтора идёт.
    timer: bool,
    /// Открытие сбрасывает отсчёт такта (таймер начинает ожидание заново).
    reset: u64,
    /// И6 (Р13.9 п. 1): за окно склейки открылся новый кошелёк — одно красное пачкой со всеми открытыми.
    red_due: bool,
    /// И6: строки разрешившихся за окно склейки — одно зелёное пачкой.
    green_now: Vec<String>,
    /// Окно склейки идёт (задача flush запущена).
    flushing: bool,
}

static ST: LazyLock<Mutex<St>> = LazyLock::new(Default::default);
/// Номер последнего поставленного повтора (устаревший повтор не отправляется).
static GEN: AtomicU64 = AtomicU64::new(0);
static WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

fn st() -> MutexGuard<'static, St> {
    ST.lock().unwrap_or_else(|p| p.into_inner())
}

/// Что делает: событие очереди кошелька (см. шапку). Принимает: отправителя, событие, имя кошелька, тикер газа
/// площадки (dex.gas_ticker). Ошибок нет.
pub fn on_event(n: &Notifier, q: &WalletQueue, name: &str, ticker: &str) {
    let key = (
        q.venue.0.clone(),
        q.account.as_ref().map(|a| a.0.clone()).unwrap_or_default(),
    );
    let mut s = st();
    if let Some(stall) = &q.stall {
        let new = !s.open.contains_key(&key);
        let o = Open {
            name: name.into(),
            ticker: ticker.into(),
            stall: (**stall).clone(),
        };
        s.open.insert(key, o);
        if new {
            s.red_due = true;
            s.reset += 1;
            let start = !s.timer;
            s.timer = true;
            let fl = begin_flush(&mut s);
            drop(s);
            if fl {
                tokio::spawn(flush(n.clone()));
            }
            if start {
                tokio::spawn(timer(n.clone()));
            } else {
                WAKE.notify_waiters();
            }
        }
        return;
    }
    if let Some(r) = &q.resolved {
        let Some(o) = s.open.remove(&key) else {
            return;
        };
        if !s.open.is_empty() {
            s.greens.push(text::released_short(&o.name, r));
        }
        s.green_now.push(text::resolved_line(&o.name, r));
        let fl = begin_flush(&mut s);
        drop(s);
        if fl {
            tokio::spawn(flush(n.clone()));
        }
        return;
    }
    if matches!(q.state, WalletQueueState::Free) {
        // Итог не установлен адаптером — строку убрать без сообщения, если нет ждущего вопроса.
        if s.open.get(&key).is_some_and(|o| o.stall.ask.is_none()) {
            s.open.remove(&key);
        }
    }
}

/// Открывает окно склейки, если его нет. Возвращает: true — вызывающий запускает flush. Ошибок нет.
fn begin_flush(s: &mut St) -> bool {
    !std::mem::replace(&mut s.flushing, true)
}

/// Что делает: И6 (Р13.9 п. 1, spec-T А.1) — окно склейки: ждёт notify.chat_min_interval_ms (не задана — только
/// уступает очередь задач tokio: события того же такта ядра попадают в одно сообщение), затем одно красное пачкой со
/// всеми открытыми (если за окно был новый) и одно зелёное пачкой с разрешившимися — важная полоса. Принимает:
/// отправителя. Ошибок нет.
async fn flush(n: Notifier) {
    match n
        .settings
        .integer(super::dispatch::CHAT_MIN_INTERVAL, At::default())
        .ok()
        .filter(|m| *m > 0)
    {
        Some(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
        None => tokio::task::yield_now().await,
    }
    let (red_body, green) = {
        let mut s = st();
        s.flushing = false;
        let r = (std::mem::take(&mut s.red_due) && !s.open.is_empty()).then(|| red(&s));
        (r, std::mem::take(&mut s.green_now))
    };
    if let Some(b) = red_body {
        n.queued(EVENT, None, &b, None);
    }
    if !green.is_empty() {
        let body = format!("{}\n{}", text::green_head(green.len()), green.join("\n"));
        n.queued(EVENT, None, &body, None);
    }
}

/// Текст красной пачки: заголовок и строки открытых, самое долгое застревание сверху. Ошибок нет.
fn red(s: &St) -> String {
    let now = Utc::now();
    let mut v: Vec<&Open> = s.open.values().collect();
    v.sort_by_key(|o| o.stall.since);
    let mut lines = vec![text::red_head(v.len())];
    for o in v {
        let secs = (now - o.stall.since).num_seconds().max(0) as u64;
        lines.push(text::stall_line(&o.name, &o.stall, secs, &o.ticker));
    }
    lines.join("\n")
}

/// Что делает: таймер повтора — пока есть открытые; интервал перечитывается каждый такт (не задан — ждёт открытия или
/// смены и проверяет снова). Принимает: отправителя. Ошибок нет.
async fn timer(n: Notifier) {
    loop {
        let reset = st().reset;
        let every = n
            .settings
            .integer(REPEAT, At::default())
            .ok()
            .filter(|s| *s > 0);
        let wake = WAKE.notified();
        match every {
            Some(secs) => {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                    _ = wake => continue,
                }
            }
            None => {
                wake.await;
                continue;
            }
        }
        let mut s = st();
        if s.open.is_empty() {
            s.timer = false;
            s.greens.clear();
            return;
        }
        if s.reset != reset {
            continue;
        }
        let mut body = red(&s);
        for g in s.greens.drain(..) {
            body.push('\n');
            body.push_str(&g);
        }
        drop(s);
        repeat(&n, body);
    }
}

/// Повтор в полосу «повтор алерта»; устаревший к моменту отправки (поставлен новый) — пропуск. Ошибок нет.
fn repeat(n: &Notifier, body: String) {
    let tick = GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let n2 = n.clone();
    let job = async move {
        if GEN.load(Ordering::Acquire) == tick {
            n2.deliver(EVENT, None, &body, None).await;
        }
    };
    super::queue::push_repeat(n, EVENT, None, Box::pin(job));
}

/// Открытых кошельков сейчас (экран, тесты). Ошибок нет.
pub fn open_count() -> usize {
    st().open.len()
}
