//! Файл: gateway/own_op.rs
//! Что делает: решение 619 — «это наша операция?» при выяснении неизвестного исхода (Venue::resolve_trade, resolve_withdraw).
//! - ордер (order): запись, найденная по своему ID, — наша, только если совпали свой ID, символ, сторона, отправленное
//!   количество, а создана она не раньше отправки. Свой ID — метка миллисекунд, она повторяется раз в 10⁹ мс (решение 114),
//!   а HTX отдаёт последний ордер с таким ID: без времени и суммы можно принять чужой. Не совпало или поля нет —
//!   NotApplicable: сразу человек;
//! - вывод у биржи без своего ID (one): годится ровно одна запись с теми же реквизитами после отправки; несколько —
//!   NotApplicable; ни одной — «пока не найден», это не «не ушёл». Запись, уже отданная другому выводу бота (claim),
//!   второй раз не отдаётся: два одинаковых вывода не получат один ID.
//!
//! Предел: вывод, который человек сделал в кабинете биржи после отправки бота на тот же адрес и ту же сумму, не отличить,
//! если вывода бота в истории нет. Память claim — на процесс: исход выясняет задача сделки, перезапуск её не продолжает.
//! Кто вызывает: venues/{binance, htx, poloniex, phemex, kraken, coinex}/resolve.rs, {phemex, kraken}/transfers.rs.
//! От чего зависит: gateway/{errors, pending}.rs, core/types. Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use rust_decimal::Decimal;

use crate::core::types::{Side, VenueId};

use super::errors::{ErrorCode, GatewayError, GatewayResult};
use super::pending::PendingRef;

/// Допуск расхождения часов бота и биржи для времени создания ордера, мс. Не настройка: наибольшее расхождение, при котором
/// HTX ещё принимает подпись (Timestamp «valid within 5 minutes», https://huobiapi.github.io/docs/spot/v1/en/); до повтора
/// метки своего ID (10⁹ мс) далеко.
pub const CLOCK_SLACK_MS: i64 = 300_000;

/// Поля найденного ордера, как их прислала биржа. None — поля нет.
#[derive(Debug, Default)]
pub struct Seen {
    pub client: Option<String>,
    pub symbol: Option<String>,
    pub side: Option<String>,
    pub qty: Option<Decimal>,
    pub created_ms: Option<i64>,
}

/// «Не наша или не подтверждена» — исход выясняет человек. Ошибок нет.
pub fn stranger(venue: &VenueId, why: &str) -> GatewayError {
    let m = format!("найденная запись не подтверждена как наша: {why} — исход проверяет человек");
    GatewayError::new(ErrorCode::NotApplicable, Some(venue.clone()), m)
}

/// Что делает: найденный ордер — наш (шапка). Принимает: площадку, сторону запроса, «чем найти», поля ордера.
/// Ошибки: NotApplicable — что не совпало или чего биржа не прислала.
pub fn order(venue: &VenueId, side: Side, p: &PendingRef, s: &Seen) -> GatewayResult<()> {
    let want_side = if side == Side::Buy { "buy" } else { "sell" };
    let same = |a: &Option<String>, b: Option<&str>| matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
    let why = if s.client.is_none() || s.client != p.client_id {
        format!("свой ID {:?}, у записи {:?}", p.client_id, s.client)
    } else if !same(&s.symbol, p.symbol.as_deref()) {
        format!("пара {:?}, у записи {:?}", p.symbol, s.symbol)
    } else if !same(&s.side, Some(want_side)) {
        format!("сторона {want_side}, у записи {:?}", s.side)
    } else if s.qty.is_none() || s.qty != p.sent_qty {
        format!("количество {:?}, у записи {:?}", p.sent_qty, s.qty)
    } else if !since(p.sent_at_s, s.created_ms, CLOCK_SLACK_MS) {
        format!("отправлен в {:?} с, создан в {:?} мс", p.sent_at_s, s.created_ms)
    } else {
        return Ok(());
    };
    Err(stranger(venue, &why))
}

/// Что делает: запись создана не раньше отправки. Принимает: время отправки (Unix, с), время записи (мс), допуск часов (мс).
/// Нет любого из времён — нет. Ошибок нет.
pub fn since(sent_s: Option<i64>, created_ms: Option<i64>, slack_ms: i64) -> bool {
    matches!((sent_s, created_ms), (Some(s), Some(c)) if c >= s.saturating_mul(1000).saturating_sub(slack_ms))
}

/// Ключ учёта вывода у биржи, где своего ID вывода нет: бирже не отправляется, нужен ядру (PendingRef::key) и claim.
/// Принимает: время отправки (мс), сделку. Ошибок нет.
pub fn label(sent_ms: i64, deal: &str) -> String {
    format!("w{sent_ms}_{deal}")
}

/// Чей вывод: (площадка, ID вывода) → ключ операции бота.
static OWNERS: LazyLock<Mutex<HashMap<(String, String), String>>> = LazyLock::new(Default::default);

/// Что делает: записывает ID вывода за операцией (принятый биржей вывод или найденный в истории). Чужой ID не
/// перезаписывается. Принимает: площадку, ID вывода, ключ операции. Ошибок нет.
pub fn claim(venue: &VenueId, id: &str, key: &str) {
    let mut m = OWNERS.lock().unwrap_or_else(PoisonError::into_inner);
    m.entry((venue.0.clone(), id.to_string())).or_insert_with(|| key.to_string());
}

/// Что делает: вывод операции `key` среди совпавших записей (шапка). Принимает: площадку, ключ, ID записей с теми же
/// реквизитами после отправки. Возвращает: Some(ID) — ровно одна свободная, она записана за операцией; None — ни одной.
/// Ошибки: NotApplicable — больше одной.
pub fn one(venue: &VenueId, key: &str, ids: Vec<String>) -> GatewayResult<Option<String>> {
    let mut m = OWNERS.lock().unwrap_or_else(PoisonError::into_inner);
    let of = |id: &String| (venue.0.clone(), id.clone());
    let free: Vec<String> = ids.into_iter().filter(|id| m.get(&of(id)).is_none_or(|k| k == key)).collect();
    match free.as_slice() {
        [] => Ok(None),
        [id] => {
            m.insert(of(id), key.to_string());
            Ok(Some(id.clone()))
        }
        many => Err(stranger(venue, &format!("{} записей с теми же реквизитами ({})", many.len(), many.join(", ")))),
    }
}
