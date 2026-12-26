//! Файл: venues/bingx/rate_block.rs
//! Что делает: решение 496 (дополнение решений 204 и 244) — два ограничителя запросов REST BingX по фактам инцидента
//! 04.12.2026 (в журнале бота 662 записи с кодом 100410; статус вывода опрашивали несколько выводов сразу, каждый
//! своим циклом с шагом venue.status_poll_ms):
//! 1. блокировка эндпоинта по коду 100410: срок — из ответа (fees_pause::term: метка в прежнем или новом тексте,
//!    «(in Ns)», Retry-After; не дольше 305 с), до его конца запросы к ЭТОМУ пути не отправляются — сразу RateLimited с
//!    постоянным текстом «закрыт биржей до …» (rate_pause::gate); ручная работа ждёт конец блокировки
//!    (gateway/patience.rs — через rate_pause::pause_left_ms). Срока в ответе нет — блокировки нет;
//! 2. общий на процесс интервал запросов истории выводов (статус вывода и поиск вывода при позднем выяснении): не
//!    чаще одного запроса в venue.status_poll_ms [bingx], сколько бы выводов ни опрашивалось одновременно.
//!
//! Решение 684: BingX сменил текст 100410 (живой случай 26.12.2026) — метка не находилась, паузы не было. Теперь понятны
//! оба текста; конец блокировки хранится монотонным временем (перевод часов его не сдвигает); новая блокировка — одна
//! запись Warn с HTTP-статусом, Retry-After, сроком и его источником; ответ без срока — Warn со статусом.
//! Кто вызывает: rate_pause.rs (left_ms, gate_text), rest.rs (on_reply — разбор ответа), transfers.rs и resolve.rs
//! (spaced — перед запросом истории выводов).
//! От чего зависит: fees_pause.rs (term), ctx.rs, chrono, tokio.
//! Настройки: venue.status_poll_ms [bingx] (не задана — интервала нет, как раньше).
//!
//! Официально: лимит истории выводов — «Rate limit: 10 requests/s per UID» (spot-wallet/api-reference.md, шапка
//! resolve.rs); новый текст 100410, Retry-After и срок до 300 с на путь — error-codes.md и rate-limits.md (ссылки и
//! цитаты — fees_pause.rs). Прежнего текста в документации нет — он из журнала бота. Тела ответов 100410 целиком не
//! записаны — в журнале только поле msg.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use serde_json::json;

use crate::storage::journal::Level;

use super::ctx::{Ctx, ID};
use super::fees_pause::{self, Term};
use super::rate_pause::{KIND, ms_up};

/// Код ответа BingX «эндпоинт в периоде блокировки по частоте».
pub const CODE: i64 = 100_410;

/// Блокировка пути.
#[derive(Clone, Copy)]
struct Block {
    /// Конец — монотонное время: по нему решается, слать ли запрос.
    until: Instant,
    /// Тот же конец по часам, unix мс — только для текста.
    at_ms: i64,
}

/// Блокировки эндпоинтов: путь → конец. Один адаптер BingX на процесс.
static BLOCKED: LazyLock<RwLock<HashMap<String, Block>>> = LazyLock::new(Default::default);
/// Запись «текст 100410 сменился» уже сделана в этом процессе.
static UNKNOWN: AtomicBool = AtomicBool::new(false);
/// Момент последнего запроса истории выводов (общий на процесс); замок держится на время ожидания — запросы идут
/// по одному, с интервалом.
static LAST: LazyLock<tokio::sync::Mutex<Option<Instant>>> = LazyLock::new(Default::default);

/// Что делает: запоминает блокировку пути (более поздний конец сильнее). Принимает: путь, срок. Возвращает: true — до
/// этого путь был открыт (новая блокировка). Ошибок нет.
fn block(path: &str, term: Term) -> bool {
    let now = Instant::now();
    let new = Block {
        until: now + Duration::from_millis(term.ms),
        at_ms: Utc::now().timestamp_millis() + term.ms as i64,
    };
    let mut m = BLOCKED.write().unwrap_or_else(|p| p.into_inner());
    let old = m.get(path).copied();
    if old.is_none_or(|o| o.until < new.until) {
        m.insert(path.to_string(), new);
    }
    old.is_none_or(|o| o.until <= now)
}

/// Что делает: ответ с кодом — при 100410 со сроком закрывает путь; новая блокировка — запись Warn. Текст с числом,
/// похожим на метку, но без известного ключа — одна запись Warn на процесс. Срока нет — запись Warn со статусом (429 и
/// 418 уже записал rate_pause.rs). Принимает: окружение, путь, HTTP-статус,
/// код, текст msg, Retry-After (с). Ошибок нет.
pub async fn on_reply(
    ctx: &Ctx,
    path: &str,
    status: u16,
    code: i64,
    msg: &str,
    retry_after_s: Option<u64>,
) {
    if code != CODE {
        return;
    }
    let term = fees_pause::term(msg, retry_after_s, Utc::now().timestamp_millis());
    let fresh = term.is_some_and(|t| block(path, t));
    let data = json!({
        "path": path, "status": status, "retry_after_s": retry_after_s, "msg": msg,
        "wait_ms": term.map(|t| t.ms), "from": term.map(|t| t.from),
    });
    let text = if fees_pause::unknown_mark(msg) && !UNKNOWN.swap(true, Ordering::Relaxed) {
        format!("BingX {path}: текст кода 100410 сменился, метка не распознана: {msg}")
    } else if let Some(t) = term.filter(|_| fresh) {
        let header = retry_after_s.map_or("нет".to_string(), |s| format!("{s} с"));
        format!(
            "BingX {path}: код 100410 — запросы к этому эндпоинту остановлены на {} мс ({}); HTTP {status}, Retry-After: {header}",
            t.ms, t.from
        )
    } else if term.is_none() && !matches!(status, 418 | 429) {
        format!("BingX {path}: код 100410 без срока — паузы нет; HTTP {status}: {msg}")
    } else {
        return;
    };
    let _ = ctx
        .journal
        .write(Level::Warn, KIND, Some(ID), text, Some(data))
        .await;
}

/// Блокировка пути, если она ещё идёт: (остаток мс с округлением вверх, конец по часам). Ошибок нет.
fn active(path: &str) -> Option<(i64, i64)> {
    let m = BLOCKED.read().unwrap_or_else(|p| p.into_inner());
    let b = m.get(path)?;
    let left = b.until.saturating_duration_since(Instant::now());
    (!left.is_zero()).then(|| (ms_up(left), b.at_ms))
}

/// Остаток блокировки пути, мс; 0 — блокировки нет. Принимает: путь. Ошибок нет.
pub fn left_ms(path: &str) -> i64 {
    active(path).map_or(0, |(left, _)| left)
}

/// Что делает: текст отказа, если путь заблокирован (постоянный, пока срок не сменился, — журнал не раздувается
/// разными остатками). Принимает: путь. Возвращает: None — блокировки нет. Ошибок нет.
pub fn gate_text(path: &str) -> Option<String> {
    let (_, at_ms) = active(path)?;
    let at = Utc.timestamp_millis_opt(at_ms).single()?;
    Some(format!(
        "BingX {path}: эндпоинт закрыт биржей (код 100410) до {} UTC — запрос не отправлен",
        at.format("%H:%M:%S%.3f")
    ))
}

/// Что делает: сколько ждать до следующего запроса (чистая часть spaced). Принимает: момент прошлого запроса (None —
/// не было), сейчас, интервал. Возвращает: ожидание (0 — можно сразу). Ошибок нет.
pub fn gap(last: Option<Instant>, now: Instant, every: Duration) -> Duration {
    last.map_or(Duration::ZERO, |l| {
        (l + every).saturating_duration_since(now)
    })
}

/// Что делает: очередь запросов истории выводов — ждёт, пока с прошлого такого запроса (любого вывода) пройдёт
/// venue.status_poll_ms. Принимает: окружение. Ошибок нет: настройка не задана — без ожидания.
pub async fn spaced(ctx: &Ctx) {
    let Ok(ms) = ctx.int("venue.status_poll_ms") else {
        return;
    };
    // Решение 575: признак «запрос начат» (gateway/request_start.rs) — до замка Queued, после отметки Started.
    crate::gateway::request_start::queued();
    let mut last = LAST.lock().await;
    let wait = gap(*last, Instant::now(), Duration::from_millis(ms));
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
    *last = Some(Instant::now());
    crate::gateway::request_start::started();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Конец блокировки: новая — true; более короткий срок её не сокращает и новой не считается; пути раздельны;
    /// остаток — вверх до мс; срок кончился — путь открыт, следующая снова новая.
    #[test]
    fn block_keeps_the_later_end() {
        let t = |ms| Term {
            ms, from: "тест"
        };
        assert!(block("/тест/срок", t(60_000)));
        assert!(!block("/тест/срок", t(1_000)));
        assert!((59_000..=60_000).contains(&left_ms("/тест/срок")));
        assert!(gate_text("/тест/срок").unwrap().contains("закрыт биржей"));
        assert_eq!(left_ms("/тест/другой"), 0);
        assert!(gate_text("/тест/другой").is_none());
        assert!(block("/тест/миг", t(1)));
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(left_ms("/тест/миг"), 0);
        assert!(gate_text("/тест/миг").is_none());
        assert!(block("/тест/миг", t(1)));
    }

    /// Интервал очереди на переданных моментах времени: первого запроса не ждём; следующий — остаток интервала;
    /// интервал прошёл — не ждём. Шаг 500 мс — venue.status_poll_ms [bingx] на момент инцидента.
    #[test]
    fn gap_between_history_requests() {
        let every = Duration::from_millis(500);
        let t0 = Instant::now();
        assert_eq!(gap(None, t0, every), Duration::ZERO);
        assert_eq!(
            gap(Some(t0), t0 + Duration::from_millis(120), every),
            Duration::from_millis(380)
        );
        assert_eq!(
            gap(Some(t0), t0 + Duration::from_millis(700), every),
            Duration::ZERO
        );
    }
}
