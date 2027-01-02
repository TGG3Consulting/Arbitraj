//! Файл: venues/own_id.rs
//! Что делает: решение 770, проект 6.3 и 6.6 — ордер со своим ID от ядра (TradeRequest.client_id). Его ставит только обмен валют возврата: ID записан в базу
//! до отправки, и после обрыва ордер ищут по нему. Один ID — один ордер: подбора цены и деления объёма внутри адаптера у такого ордера нет (band_sell.rs,
//! cut_sell.rs), новую попытку решает ядро. trade такого ордера справочник не перечитывает и другого количества не ставит. Обычный ордер — без ID от ядра: ID даёт генератор биржи, как раньше.
//! Кто вызывает: venues/<биржа>/{mod, order_rules, trade}.rs, band_sell.rs, cut_sell.rs. От чего зависит: core/types, gateway/{errors, pending, unsent}.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{TradeRequest, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

/// ID ордера: ядра, если он в запросе, иначе новый — `fresh`. Ошибок нет.
pub fn of(req: &TradeRequest, fresh: impl FnOnce() -> String) -> String {
    req.client_id.clone().unwrap_or_else(fresh)
}

/// Ставит ли ордер ядро со своим ID — обмен валют. Ошибок нет.
pub fn fixed(req: &TradeRequest) -> bool {
    req.client_id.is_some()
}

/// Подготовленный ордер ядру: запрос с отправляемым количеством и ID, и «чем найти». Ошибок нет.
pub fn prepared(mut req: TradeRequest, found: PendingRef) -> (TradeRequest, PendingRef) {
    req.client_id = found.client_id.clone();
    req.qty = found.sent_qty.unwrap_or(req.qty);
    (req, found)
}

/// Ордер обмена уходит с тем количеством, что записано в базе: после перезапуска его узнают по нему (gateway/own_op.rs). Принимает: запрос, количество по нынешним
/// правилам пары. Ошибки: OrderRejected — правила сменились после prepare_order, ордер не отправлен. Обычный ордер — всегда да. Цена не сверяется: в «чем
/// найти» её нет, а округление не делает её хуже предела запроса.
pub fn unchanged(req: &TradeRequest, qty: Decimal) -> GatewayResult<()> {
    if !fixed(req) || qty == req.qty {
        return Ok(());
    }
    let m = format!("{}: правила пары сменились после записи ID: записано количество {}, теперь {qty} — ордер не отправлен (решение 770)", req.asset.ticker, req.qty);
    Err(unsent(GatewayError::new(ErrorCode::OrderRejected, None, m), req))
}

/// Отказ до отправки ордера обмена — с меткой «не отправлялся» (gateway/unsent.rs): код тот же, что у отказа биржи, а искать такой ордер незачем. Обычный
/// ордер — та же ошибка без метки. Ошибок нет.
pub fn unsent(e: GatewayError, req: &TradeRequest) -> GatewayError {
    if fixed(req) { e.before_send() } else { e }
}

/// Рыночная продажа своего ID от ядра не несёт: такой ордер ушёл бы с ID, которого нет в базе. Принимает: ID площадки, запрос. Ошибки: NotApplicable — ордер не отправлен.
pub fn not_market(venue: &str, req: &TradeRequest) -> GatewayResult<()> {
    if !fixed(req) {
        return Ok(());
    }
    let m = "рыночная продажа с ID от ядра не ставится — ордер не отправлен (решение 770)";
    Err(unsent(GatewayError::new(ErrorCode::NotApplicable, Some(VenueId(venue.into())), m), req))
}

/// Отказ постановки. У обычного ордера — та же ошибка, как раньше: только «такой ID уже есть» (DuplicateOrderId) остаётся OrderRejected, ID у него каждый раз новый.
/// У ордера обмена от ответа зависит, можно ли ставить новый, поэтому верим лишь доказанному:
/// - ответа биржи не было (сырого текста нет) и запрос не ушёл — своя пауза, ключи, настройки, соединение не установлено ни с одним адресом (rest.rs идёт на
///   резервный адрес только после этого) — метка «не отправлялся»;
/// - биржа ответила отказом по существу — он и есть. OrderRejected errors.rs ставит и незнакомому коду, поэтому ему верим, только если код назван отказом ордера:
///   `firm` — errors.rs этой биржи;
/// - HTTP 403 без кода биржи — отказ, но не ключа: RateLimited (bare_403);
/// - остальное — сбой на стороне биржи, незнакомый или неясный код, что угодно ещё — OutcomeUnknown: ордер ищут.
///
/// Ошибок нет.
pub fn refused(e: GatewayError, req: &TradeRequest, firm: fn(&GatewayError) -> bool) -> GatewayError {
    if !fixed(req) {
        return match e.code {
            ErrorCode::DuplicateOrderId => GatewayError { code: ErrorCode::OrderRejected, ..e },
            _ => e,
        };
    }
    if e.raw.is_none() && LOCAL.contains(&e.code) {
        return e.before_send();
    }
    if bare_403(&e) {
        return GatewayError { code: ErrorCode::RateLimited, ..e };
    }
    let known = SURE.contains(&e.code) || (e.code == ErrorCode::OrderRejected && firm(&e));
    if e.raw.is_some() && !e.server_error && known {
        return e;
    }
    let message = format!("{} — ордер мог быть принят, итог не получен", e.message);
    GatewayError { code: ErrorCode::OutcomeUnknown, message, ..e }
}

/// Ответ биржи `is` у ордера обмена отказом не считается, хотя единый код у него — отказ (лимит, ключ, деньги): документы не говорят, что ордер не принят. Дальше
/// refused делает из него «исход неизвестен». Своя пауза до отправки (сырого ответа нет) и обычный ордер — та же ошибка. Ошибок нет.
pub fn vague(e: GatewayError, req: &TradeRequest, is: bool) -> GatewayError {
    if is && fixed(req) && e.raw.is_some() { GatewayError { code: ErrorCode::Timeout, ..e } } else { e }
}

/// HTTP 403 без кода биржи в теле: ответил не движок, а защита сайта (WAF) или общий запрет, — ключ и права ни при чём, проходит сам, как лимит. Код в ответе назван —
/// текст errors.rs всех бирж тогда «Биржа, код …», без него — «Биржа: …». Ошибок нет.
fn bare_403(e: &GatewayError) -> bool {
    let named = e.message.find([',', ':']).is_none_or(|i| e.message[i..].starts_with(','));
    e.code == ErrorCode::InsufficientPermissions && e.raw.is_some() && !named && e.message.contains("HTTP 403")
}

/// Коды своих отказов до отправки (rest.rs, reply.rs gate, ctx.rs бирж): без сырого ответа другого источника у них нет — потерянный ответ у ордера несёт OutcomeUnknown.
const LOCAL: [ErrorCode; 6] = [
    ErrorCode::Unreachable,
    ErrorCode::RateLimited,
    ErrorCode::SecretsLocked,
    ErrorCode::NotConfigured,
    ErrorCode::InvalidCredentials,
    ErrorCode::InsufficientPermissions,
];

/// Назван ли код ответа среди `codes`. Принимает: ошибку, начало её текста до кода (как пишет errors.rs биржи: «OKX, код »), коды. Ошибок нет.
pub fn named(e: &GatewayError, head: &str, codes: &[&str]) -> bool {
    let Some(rest) = e.message.strip_prefix(head) else { return false };
    let ends = |c: Option<char>| !c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    codes.iter().any(|code| rest.strip_prefix(code).is_some_and(|tail| ends(tail.chars().next())))
}

/// На запрос ордера биржа ответила своим кодом (`head` — начало текста до него, как в named), и это не её сбой, не лимит, не ключ и не время запроса (`clock` — его коды): спрашивать ещё раз незачем.
/// Ошибок нет.
pub fn told(e: &GatewayError, head: &str, clock: &[&str]) -> bool {
    use ErrorCode as C;
    let again = matches!(
        e.code,
        C::RateLimited | C::Timeout | C::Unreachable | C::VenueNotConnected | C::SecretsLocked | C::NotConfigured | C::InvalidCredentials | C::InsufficientPermissions | C::IpNotAllowed
    );
    !again && !e.server_error && e.message.starts_with(head) && !named(e, head, clock)
}

/// Отказы биржи по существу: эти коды errors.rs ставит только названным ответам. Ордера нет, а у DuplicateOrderId он есть — его ищет ядро.
const SURE: [ErrorCode; 7] = [
    ErrorCode::InsufficientBalance,
    ErrorCode::PriceOutOfRange,
    ErrorCode::DuplicateOrderId,
    ErrorCode::RateLimited,
    ErrorCode::InvalidCredentials,
    ErrorCode::InsufficientPermissions,
    ErrorCode::IpNotAllowed,
];
