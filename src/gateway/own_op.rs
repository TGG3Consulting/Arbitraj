//! Файл: gateway/own_op.rs
//! Что делает: решение 619 — «это наша операция?» при выяснении неизвестного исхода (Venue::resolve_trade, resolve_withdraw).
//! - ордер (order): запись, найденная по своему ID, — наша, только если совпали свой ID, символ, сторона, отправленное
//!   количество, а создана она не раньше отправки. Свой ID — метка миллисекунд, она повторяется раз в 10⁹ мс (решение 114),
//!   а HTX отдаёт последний ордер с таким ID: без времени и суммы можно принять чужой. Не совпало или поля нет —
//!   NotApplicable: сразу человек;
//! - вывод у биржи без своего ID (one): годится ровно одна запись с теми же реквизитами после отправки; несколько —
//!   NotApplicable; ни одной — «пока не найден», это не «не ушёл». Запись, уже отданная другому выводу бота (claim, own —
//!   и из базы после перезапуска), второй раз не отдаётся;
//! - пока другой вывод бота с теми же реквизитами отправлен, а его исход не известен (begin), единственная запись может быть
//!   его: не отдаётся никому — «пока не найден», по сроку исход проверяет человек. Поэтому запись вывода Б не достанется
//!   более раннему выводу А, которого биржа не создала.
//!
//! Предел: вывод, который человек сделал в кабинете биржи после отправки бота (или раньше неё не больше чем на допуск часов)
//! на тот же адрес и ту же сумму, не отличить, если вывода бота в истории нет.
//! Кто вызывает: venues/{binance, htx, poloniex, phemex, kraken, coinex}/resolve.rs, {phemex, kraken}/transfers.rs;
//! core/cash_transfer/clue.rs (own, begin — из базы при запуске).
//! От чего зависит: gateway/{errors, pending}.rs, core/types. Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};

use rust_decimal::Decimal;

use crate::core::types::{Side, VenueId, WithdrawRequest};

use super::errors::{ErrorCode, GatewayError, GatewayResult};
use super::pending::PendingRef;

/// Допуск расхождения часов бота и биржи для времени создания ордера, мс. Не настройка: наибольшее расхождение, при котором
/// HTX ещё принимает подпись (Timestamp «valid within 5 minutes», https://huobiapi.github.io/docs/spot/v1/en/); до повтора
/// метки своего ID (10⁹ мс) далеко.
pub const CLOCK_SLACK_MS: i64 = 300_000;

/// Допуск часов для времени создания вывода у биржи, где настройки срока подписанного запроса нет (Kraken: только nonce), мс.
/// Не настройка: время отправки записано с точностью до секунды, вторая секунда — расхождение часов по NTP (решение 619).
pub const WITHDRAW_SLACK_MS: i64 = 2_000;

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
/// Принимает: время отправки (мс), сделку. Ошибок нет. В процессе ключи не повторяются: два вывода одной сделки в одну
/// миллисекунду с общим ключом считались бы одним, и запись первого досталась бы второму. Время вывода — в PendingRef, не здесь.
pub fn label(sent_ms: i64, deal: &str) -> String {
    static LAST: Mutex<i64> = Mutex::new(0);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    *last = sent_ms.max(last.saturating_add(1));
    format!("w{}_{deal}", *last)
}

/// Реквизиты вывода одной строкой: одинаковые выводы — одна строка. Принимает: запрос, отправленную сумму. Ошибок нет.
pub fn terms(req: &WithdrawRequest, amount: Decimal) -> String {
    format!("{}|{}|{}|{}", req.asset.ticker, req.network, req.address, amount.normalize()).to_ascii_lowercase()
}

/// Учёт выводов бота: (площадка, ID вывода) → ключ операции; отправленные без исхода (площадка, ключ) → реквизиты; операции,
/// чью запись биржа подтвердила за другим выводом.
#[derive(Default)]
struct Book {
    owners: HashMap<(String, String), String>,
    open: HashMap<(String, String), String>,
    disputed: HashSet<(String, String)>,
}

static BOOK: LazyLock<Mutex<Book>> = LazyLock::new(Default::default);

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn at(venue: &VenueId, x: &str) -> (String, String) {
    (venue.0.clone(), x.to_string())
}

/// Вывод сейчас уйдёт (или ушёл до перезапуска без известного исхода). Принимает: площадку, ключ, реквизиты. Ошибок нет.
pub fn begin(venue: &VenueId, key: &str, terms: &str) {
    book().open.insert(at(venue, key), terms.to_string());
}

/// Биржа точно отказала: вывода нет. Ошибок нет.
pub fn refused(venue: &VenueId, key: &str) {
    book().open.remove(&at(venue, key));
}

/// ID вывода из базы — занят (после перезапуска). Уже известный владелец остаётся. Ошибок нет.
pub fn own(venue: &VenueId, id: &str, key: &str) {
    book().owners.entry(at(venue, id)).or_insert_with(|| key.to_string());
}

/// Что делает: исход вывода известен — биржа назвала его ID. Принимает: площадку, ID, ключ операции. Возвращает: Some(текст
/// для журнала, Error) — ID был засчитан другой операции: он переходит этой, а та — к человеку (one). Ошибок нет.
pub fn claim(venue: &VenueId, id: &str, key: &str) -> Option<String> {
    let mut b = book();
    b.open.remove(&at(venue, key));
    let old = b.owners.insert(at(venue, id), key.to_string()).filter(|k| k != key)?;
    b.disputed.insert(at(venue, &old));
    Some(format!("Вывод {id} биржа подтвердила за операцией {key}, а был засчитан операции {old} — исход {old} проверьте вручную"))
}

/// Что делает: вывод операции `key` среди совпавших записей (шапка). Принимает: площадку, ключ, реквизиты (terms), ID записей с
/// теми же реквизитами. Возвращает: Some(ID) — ровно одна свободная, она записана за операцией; None — ни одной или она может
/// быть другого вывода без исхода. Ошибки: NotApplicable — больше одной, либо запись операции оказалась чужой (claim).
pub fn one(venue: &VenueId, key: &str, terms: &str, ids: Vec<String>) -> GatewayResult<Option<String>> {
    let (mut b, me) = (book(), at(venue, key));
    if b.disputed.contains(&me) {
        return Err(stranger(venue, "она принадлежит другому выводу бота"));
    }
    let free: Vec<String> = ids.into_iter().filter(|id| b.owners.get(&at(venue, id)).is_none_or(|k| k == key)).collect();
    match free.as_slice() {
        [] => Ok(None),
        [_] if b.open.iter().any(|(k, t)| k.0 == venue.0 && *k != me && t == terms) => Ok(None),
        [id] => {
            b.owners.insert(at(venue, id), key.to_string());
            b.open.remove(&me);
            Ok(Some(id.clone()))
        }
        many => Err(stranger(venue, &format!("{} записей с теми же реквизитами ({})", many.len(), many.join(", ")))),
    }
}
