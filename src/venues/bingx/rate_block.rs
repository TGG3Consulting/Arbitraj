//! Файл: venues/bingx/rate_block.rs
//! Что делает: решение 496 (дополнение решений 204 и 244) — два ограничителя запросов REST BingX по фактам инцидента
//! 04.12.2026 (в журнале бота 662 записи с кодом 100410; статус вывода опрашивали несколько выводов сразу, каждый
//! своим циклом с шагом venue.status_poll_ms):
//! 1. блокировка эндпоинта по коду 100410 («The endpoint trigger frequency limit rule is currently in the disabled
//!    period and will be unblocked after <мс эпохи>»): момент разблокировки берётся из текста ответа
//!    (fees_pause::unblock_at), до него запросы к ЭТОМУ пути не отправляются — сразу RateLimited с постоянным текстом
//!    «закрыт биржей до …» (rate_pause::gate); ручная работа ждёт конец блокировки (gateway/patience.rs — через
//!    rate_pause::pause_left_ms). Ответ 100410 без метки («rate limited») блокировку не ставит — срок неизвестен;
//! 2. общий на процесс интервал запросов истории выводов (статус вывода и поиск вывода при позднем выяснении): не
//!    чаще одного запроса в venue.status_poll_ms [bingx], сколько бы выводов ни опрашивалось одновременно.
//!
//! Кто вызывает: rate_pause.rs (left_ms, gate_text), rest.rs (on_code — разбор ответа), transfers.rs и resolve.rs
//! (spaced — перед запросом истории выводов).
//! От чего зависит: fees_pause.rs (unblock_at), ctx.rs, chrono, tokio.
//! Настройки: venue.status_poll_ms [bingx] (не задана — интервала нет, как раньше).
//!
//! Официально: лимит истории выводов — «Rate limit: 10 requests/s per UID» (spot-wallet/api-reference.md, шапка
//! resolve.rs); формат текста 100410 в документации не описан — разбор по записанным текстам ответа (журнал бота
//! 06.11.2026 — fees_pause.rs; 04.12.2026 — tests/data/bsc_queue_incident_2026-12-04/bingx_100410.jsonl). Сырые тела
//! ответов с кодом 100410 не записаны — в журнале только поле msg.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};

use super::ctx::Ctx;

/// Код ответа BingX «эндпоинт в периоде блокировки по частоте».
pub const CODE: i64 = 100_410;

/// Блокировки эндпоинтов: путь → момент разблокировки (unix мс). Один адаптер BingX на процесс.
static BLOCKED: LazyLock<RwLock<HashMap<String, i64>>> = LazyLock::new(Default::default);
/// Момент последнего запроса истории выводов (общий на процесс); замок держится на время ожидания — запросы идут
/// по одному, с интервалом.
static LAST: LazyLock<tokio::sync::Mutex<Option<Instant>>> = LazyLock::new(Default::default);

/// Что делает: момент разблокировки по ответу. Принимает: код ответа, текст msg. Возвращает: unix мс или None — код
/// не 100410 либо метки в тексте нет. Ошибок нет.
pub fn until_ms(code: i64, msg: &str) -> Option<i64> {
    (code == CODE)
        .then(|| super::fees_pause::unblock_at(msg))
        .flatten()
        .map(|at| at.timestamp_millis())
}

/// Что делает: ответ с кодом — при 100410 с меткой запоминает блокировку пути (более поздняя метка сильнее).
/// Принимает: путь, код, текст msg. Ошибок нет.
pub fn on_code(path: &str, code: i64, msg: &str) {
    if let Some(until) = until_ms(code, msg) {
        let mut m = BLOCKED.write().unwrap_or_else(|p| p.into_inner());
        let e = m.entry(path.to_string()).or_insert(0);
        *e = (*e).max(until);
    }
}

/// Момент разблокировки пути, unix мс (0 — блокировки не было). Ошибок нет.
fn until_of(path: &str) -> i64 {
    let m = BLOCKED.read().unwrap_or_else(|p| p.into_inner());
    m.get(path).copied().unwrap_or(0)
}

/// Остаток блокировки пути, мс; ≤ 0 — блокировки нет. Принимает: путь. Ошибок нет.
pub fn left_ms(path: &str) -> i64 {
    until_of(path) - Utc::now().timestamp_millis()
}

/// Что делает: текст отказа, если путь заблокирован (постоянный, пока метка не сменилась, — журнал не раздувается
/// разными остатками). Принимает: путь. Возвращает: None — блокировки нет. Ошибок нет.
pub fn gate_text(path: &str) -> Option<String> {
    if left_ms(path) <= 0 {
        return None;
    }
    let at = Utc.timestamp_millis_opt(until_of(path)).single()?;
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
    // Решение 516: признак «запрос начат» (gateway/request_start.rs) — до замка Queued, после отметки Started.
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

    const RECORDED: &str =
        include_str!("../../../tests/data/bsc_queue_incident_2026-12-04/bingx_100410.jsonl");

    /// Текст ошибки записи журнала по id.
    fn message(id: u64) -> String {
        let row = RECORDED
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .find(|r| r["id"] == id)
            .unwrap();
        row["message"].as_str().unwrap().to_string()
    }

    /// Записанные тексты 04.12.2026: с меткой (id 26428040 — адрес депозита, 26546103 — сверка маршрута) — момент
    /// разблокировки из текста; «rate limited» без метки (id 26462316 — статус вывода) — блокировки нет; другой код —
    /// нет.
    #[test]
    fn recorded_100410_texts() {
        assert_eq!(until_ms(CODE, &message(26428040)), Some(1_796_424_333_501));
        assert_eq!(until_ms(CODE, &message(26546103)), Some(1_796_425_030_227));
        assert_eq!(until_ms(CODE, &message(26462316)), None);
        assert_eq!(until_ms(100_001, &message(26428040)), None);
        // Метка в прошлом — отказа нет; путь без блокировки — отказа нет.
        on_code("/тест/прошлое", CODE, &message(26428040));
        assert!(gate_text("/тест/прошлое").is_none());
        assert!(gate_text("/тест/нет").is_none());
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
