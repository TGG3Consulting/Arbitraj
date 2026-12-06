//! Файл: venues/bsc_dex/quote/graph_log.rs
//! Что делает: решение 497 (Q9) — журнал dex.router_graph без спама: отказ графа пишется только при смене причины
//! для монеты (ключ — площадка, монета и текст причины без цифр), и одна запись «граф снова даёт маршрут» при первом
//! успехе после отказа (вид dex.router_graph_back). Память — на базу журнала адаптера (Db::id). Факт: crash1 — 127 024 записи Warn за ~1 ч, 62 монеты, 75 разных текстов без чисел
//! (спецификация spec-Q-v12 §2.12). Без таймера и настройки — по событию.
//! Кто вызывает: quote/graph_route.rs (merge, failed), quote/route_fit.rs (merge).
//! От чего зависит: ничего (память процесса).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// Последняя записанная причина отказа графа по (база журнала — Db::id, площадка, монета).
type Memory = HashMap<(usize, String, String), String>;
static LAST: LazyLock<Mutex<Memory>> = LazyLock::new(Default::default);

/// Текст причины без цифр — числа (объёмы, блоки, адреса) не делают причину новой.
fn key_text(message: &str) -> String {
    message.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// Писать ли отказ графа. Принимает: номер базы журнала (Db::id), площадку, монету (тикер), текст ошибки. Возвращает: true — причина для монеты
/// новая (или первая) и запомнена; false — та же, что в прошлой записи. Ошибок нет.
pub fn failure_is_new(db: usize, venue: &str, asset: &str, message: &str) -> bool {
    let text = key_text(message);
    let mut m = LAST.lock().unwrap_or_else(|p| p.into_inner());
    let k = (db, venue.to_string(), asset.to_string());
    if m.get(&k) == Some(&text) {
        return false;
    }
    m.insert(k, text);
    true
}

/// Граф дал маршрут. Принимает: номер базы журнала, площадку, монету. Возвращает: true — до этого для монеты был записан отказ (нужна
/// одна запись «граф снова даёт маршрут»; память отказа снята). Ошибок нет.
pub fn recovered(db: usize, venue: &str, asset: &str) -> bool {
    let mut m = LAST.lock().unwrap_or_else(|p| p.into_inner());
    m.remove(&(db, venue.to_string(), asset.to_string()))
        .is_some()
}

#[cfg(test)]
#[path = "graph_log_tests.rs"]
mod tests;
