//! Файл: venues/bingx/fees_pause.rs
//! Что делает: решения 204, 496, 684 — на сколько закрыт путь BingX по ответу с кодом 100410. Чистые функции: текст msg,
//! заголовок Retry-After и «сейчас» → срок паузы и его источник. Один разбор на адаптер (решение 684).
//! Тексты с меткой разблокировки (мс эпохи):
//! - прежний — «The endpoint trigger frequency limit rule is currently in the disabled period and will be unblocked after
//!   <мс>» (журнал бота 06.11 и 04.12.2026; в документации его нет);
//! - новый — «Rate limit exceeded. Please retry after <мс> (in <с>s).» (документация; журнал бота 26.12.2026).
//!
//! Порядок источников: метка (вместе с «(in Ns)» — больший срок: часы бота могут спешить) → «(in Ns)» → Retry-After →
//! метка дальше предела и больше ничего нет — 300 с. Любой источник — не дольше CAP_S: неверное число не закроет путь
//! до перезапуска. Ни одного источника — паузы нет: по документации это мгновенное ограничение, а не блокировка.
//! Кто вызывает: rate_block.rs (term, unknown_mark), rate_pause.rs (CAP_S). fees.rs срок берёт из rate_pause.rs.
//! От чего зависит: rest.rs (MAX_RECV_WINDOW_MS).
//! Настройки: нет.
//!
//! Официально (сверено 26.12.2026): error-codes.md, строка 100410
//! (https://github.com/BingX-API/api-ai-skills/blob/main/skills/references/error-codes.md) — «returns `Rate limit exceeded. Please retry after <ms> (in <s>s).` plus HTTP
//! `Retry-After` header in seconds; per-endpoint isolated up to 300s»; rate-limits.md (в той же папке) — «if `msg` carries …
//! or `Retry-After` is present, wait until the specified unblock time before retrying».

use super::rest::MAX_RECV_WINDOW_MS;

/// Самая долгая блокировка пути, с — официально «up to 300s» (error-codes.md, код 100410).
const BLOCK_MAX_S: u64 = 300;
/// Предел любого срока паузы, с: блокировка + расхождение часов, при котором подпись ещё принимается (recvWindow,
/// authentication.md: «maximum is 5000» мс).
pub const CAP_S: u64 = BLOCK_MAX_S + MAX_RECV_WINDOW_MS / 1000;
/// Знаков в метке мс эпохи (с 2001 по 2286 год).
const MARK_DIGITS: usize = 13;

/// Срок паузы пути по ответу 100410.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Term {
    /// Сколько не слать, мс (больше 0, не больше CAP_S).
    pub ms: u64,
    /// Откуда взят срок — для журнала.
    pub from: &'static str,
}

/// Цифры сразу после `key`. Принимает: текст, ключ. Возвращает: строку цифр или None — ключа или цифр нет.
fn digits_after<'a>(msg: &'a str, key: &str) -> Option<&'a str> {
    let rest = &msg[msg.find(key)? + key.len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// Метка разблокировки, мс эпохи, как прислала биржа (число не помещается — i64::MAX). None — метки нет. Ошибок нет.
fn mark_ms(msg: &str) -> Option<i64> {
    ["unblocked after ", "retry after "]
        .iter()
        .find_map(|key| digits_after(msg, key))
        .map(|d| d.parse().unwrap_or(i64::MAX))
}

/// Секунды из «(in 300s)». None — такого куска нет или это не секунды. Ошибок нет.
fn countdown_s(msg: &str) -> Option<u64> {
    const KEY: &str = "(in ";
    let d = digits_after(msg, KEY)?;
    let tail = &msg[msg.find(KEY)? + KEY.len() + d.len()..];
    tail.starts_with("s)")
        .then(|| d.parse().unwrap_or(u64::MAX))
}

/// Что делает: срок паузы пути. Принимает: текст msg, Retry-After (с), сейчас (unix мс). Возвращает: срок и источник;
/// None — срока в ответе нет (или он уже прошёл). Ошибок нет.
pub fn term(msg: &str, retry_after_s: Option<u64>, now_ms: i64) -> Option<Term> {
    let ms = |s: u64| s.min(CAP_S) * 1000;
    let left = mark_ms(msg).map(|m| m.saturating_sub(now_ms));
    let mark = left
        .and_then(|l| u64::try_from(l).ok())
        .filter(|l| (1..=CAP_S * 1000).contains(l));
    let text = countdown_s(msg).filter(|s| *s > 0).map(ms);
    let header = retry_after_s.filter(|s| *s > 0).map(ms);
    let (ms, from) = match (mark, text, header) {
        (Some(m), Some(t), _) if t > m => (t, "«(in Ns)» в тексте"),
        (Some(m), _, _) => (m, "метка в тексте"),
        (None, Some(t), _) => (t, "«(in Ns)» в тексте"),
        (None, None, Some(h)) => (h, "Retry-After"),
        (None, None, None) if left.is_some_and(|l| l > 0) => (
            ms(BLOCK_MAX_S),
            "метка слишком далеко — предел документации",
        ),
        (None, None, None) => return None,
    };
    Some(Term { ms, from })
}

/// Что делает: в тексте есть число, похожее на метку, а известного ключа перед ним нет — биржа снова сменила текст.
/// Принимает: текст msg. Возвращает: да/нет. Ошибок нет.
pub fn unknown_mark(msg: &str) -> bool {
    mark_ms(msg).is_none()
        && msg
            .split(|c: char| !c.is_ascii_digit())
            .any(|d| d.len() == MARK_DIGITS)
}

#[cfg(test)]
#[path = "fees_pause_tests.rs"]
mod tests;
