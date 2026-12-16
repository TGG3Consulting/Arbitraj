//! Файл: venues/phemex/rate_head.rs
//! Что делает: решение 562 (Р16) — заголовки лимита Phemex: срок сброса после 429 (наибольший среди
//! x-ratelimit-retry-after*, не больше окна лимита из документации) и разовая отметка «первый ответ пути» для записи
//! заголовков обычного ответа в журнал (к какой группе лимита биржа относит путь — факт из её ответа).
//! Кто вызывает: reply.rs.
//! От чего зависит: reqwest (HeaderMap).
//! Настройки: нет.
//! Официально (https://phemex-docs.github.io/#rate-limits, #rest-api-ratelimit-rules; исходник
//! source/includes/_generic.md): «Rest API has a request capacity in one minute window on user basis»; «If exceeded the
//! ratelimit, http status 429 will returned, together with a reset seconds header x-ratelimit-retry-after-<groupName>»;
//! «Below headers are returned with API response. Postfix -<groupName> is empty if group is others»;
//! x-ratelimit-remaining-*, x-ratelimit-capacity-*, x-ratelimit-retry-after-* — «Reset timeout in seconds for current
//! ratelimited user».

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, PoisonError};

use reqwest::header::HeaderMap;

/// Окно лимита пользователя, секунды: «Rest API has a request capacity in one minute window on user basis»
/// (#rate-limits) — значение протокола из официальной документации; срок сброса больше окна не принимается.
pub const WINDOW_S: u64 = 60;

/// Начало имён заголовков лимита (#rate-limits: x-ratelimit-remaining-*, x-ratelimit-capacity-*,
/// x-ratelimit-retry-after-*).
const PREFIX: &str = "x-ratelimit-";

/// Начало имени заголовка срока сброса (#rate-limits: x-ratelimit-retry-after-<groupName>, у others — без окончания).
const RETRY: &str = "x-ratelimit-retry-after";

/// Что в ответе 429 сказано о сроке сброса.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reset {
    /// Разобран: секунды (наибольшее целое больше 0) и «имя=значение» всех заголовков срока.
    Secs(u64, String),
    /// Заголовок есть, но значение не целое число секунд больше 0: «имя=сырое значение».
    Unparsed(String),
    /// Заголовков x-ratelimit-retry-after* нет.
    Absent,
}

/// Что делает: срок сброса из заголовков ответа 429 (#rate-limits). Принимает: заголовки. Возвращает: Reset. Ошибок
/// нет.
pub fn reset(h: &HeaderMap) -> Reset {
    let mut best: Option<u64> = None;
    let mut all = Vec::new();
    for (name, value) in h {
        let n = name.as_str();
        if !n.starts_with(RETRY) {
            continue;
        }
        let raw = String::from_utf8_lossy(value.as_bytes()).to_string();
        if let Ok(s) = raw.trim().parse::<u64>()
            && s > 0
        {
            best = Some(best.map_or(s, |b| b.max(s)));
        }
        all.push(format!("{n}={raw}"));
    }
    all.sort();
    match best {
        Some(s) => Reset::Secs(s, all.join("; ")),
        None if all.is_empty() => Reset::Absent,
        None => Reset::Unparsed(all.join("; ")),
    }
}

/// Что делает: заголовки лимита ответа «имя=значение; …» (все x-ratelimit-*, #rate-limits), по алфавиту.
/// Принимает: заголовки. Возвращает: строку; None — таких заголовков нет. Ошибок нет.
pub fn shown(h: &HeaderMap) -> Option<String> {
    let mut all: Vec<String> = h
        .iter()
        .filter(|(n, _)| n.as_str().starts_with(PREFIX))
        .map(|(n, v)| format!("{}={}", n.as_str(), String::from_utf8_lossy(v.as_bytes())))
        .collect();
    all.sort();
    (!all.is_empty()).then(|| all.join("; "))
}

/// Пути, чей первый ответ уже записан (за жизнь процесса).
static SEEN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Что делает: первый ли это ответ пути за жизнь процесса (отметка ставится этим вызовом; до записи в журнал — не
/// больше одной записи на путь). Принимает: путь. Возвращает: true — первый. Ошибок нет.
pub fn first(path: &str) -> bool {
    SEEN.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(path.to_string())
}
