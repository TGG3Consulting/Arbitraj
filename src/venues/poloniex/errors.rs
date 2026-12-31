//! Файл: venues/poloniex/errors.rs
//! Что делает: перевод ошибок Poloniex (HTTP-статус и поле code тела) в единые коды шлюза.
//! Кто вызывает: reply.rs, rest.rs и файлы адаптера.
//! От чего зависит: venues/band_low.rs, gateway/errors.rs, gateway/http.rs.
//! Настройки: нет.
//!
//! Официально (Spot → Error Codes, https://api-docs.poloniex.com/spot/error-code): 500 «Internal System Error», 603
//! «Internal Request Timeout», 21709 «Insufficient balance», 21601 «Account locked», 21312 «Client orderId already
//! exists», 21301 «Order not found», 21322 / 21330 / 21350 — меньше минимума, 21335–21337 — масштаб числа, 21340 /
//! 21341 — обслуживание / только post-only, 21351–21354 — торговля заморожена, US-клиенты, не подтверждён email, 21356
//! — «too much price movement», 24201 «Service busy». Кодов ключа, подписи, прав, IP и лимита запросов в таблице НЕТ:
//! статусы 400 (метка времени), 408 (recvWindow) — со страницы Authentication; 401 / 403 / 429 — по общему смыслу
//! HTTP (проверить на живых ответах, урок 15). Текст причины — поле message ответа как есть.

use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::venues::band_low::{Low, coded};

use super::ctx::ID;

/// Для какой операции пришла ошибка: от неё зависит единый код у отказов и «итог неизвестен».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Ордера.
    Trade,
    /// Вывод.
    Withdraw,
    /// Создание на бирже (адрес депозита, решение 379, ревью t165 Н1): повтор не безопасен — как у ордера и вывода, на
    /// резервный адрес только если запрос точно не отправлен; таймаут и сбой сервера — «итог неизвестен», отказ —
    /// BadResponse (как прочие операции).
    Create,
    /// Всё остальное (справочники, балансы, проверки, запрос и отмена ордера).
    Other,
}

/// Ошибка по полю code ответа и HTTP-статусу. Принимает: статус, код (строка), message, операцию, сырой ответ.
/// Возвращает: GatewayError.
pub fn from_code(status: u16, code: &str, msg: &str, op: Op, raw: &str) -> GatewayError {
    let unified = match (status, code) {
        (429, _) => ErrorCode::RateLimited,
        (401, _) => ErrorCode::InvalidCredentials,
        (403, _) => ErrorCode::InsufficientPermissions,
        (_, "21709") => ErrorCode::InsufficientBalance,
        // Решение 253, дополнение t82 (Тигран 10.11): 21601 «Account locked. Contact support» (Error Codes → Accounts,
        // сверено 11.11.2026) у вывода — аккаунт (AccountRestricted). 21711 «Currency locked» — монета, как раньше.
        (_, "21601") if op == Op::Withdraw => ErrorCode::AccountRestricted,
        // Сервер занят или внутренняя ошибка: у денег итог неизвестен.
        (_, "500" | "603" | "415" | "24201") | (500..=599, _) if op != Op::Other => {
            ErrorCode::Timeout
        }
        (_, "500" | "603" | "415" | "24201") | (500..=599, _) => ErrorCode::Unreachable,
        // Решение 268 (Тигран 14.11), Error Codes (https://api-docs.poloniex.com/spot/error-code): 21310 «Order price must
        // be less than max price», 21311 «Order price must be greater than min price» — цена лимитного ордера вне
        // диапазона биржи (PriceOutOfRange). 21356 и cancelReason сюда не входят. Только у операции ордера; рыночная
        // продажа код снимает (market_sell.rs).
        // Дополнение 268 (ревью 2): только у операции ордера (Op::Trade); у прочих операций — как до решения 268.
        (_, "21310" | "21311") if op == Op::Trade => ErrorCode::PriceOutOfRange,
        // Решение 770: 21312 «Client orderId already exists» (Error Codes, ссылка выше).
        (_, "21312") if op == Op::Trade => ErrorCode::DuplicateOrderId,
        _ => rejected(op),
    };
    let msg = if msg.is_empty() {
        "(без message)"
    } else {
        msg
    };
    GatewayError::new(
        unified,
        Some(venue()),
        format!("Poloniex, код {code}: {msg} (HTTP {status})"),
    )
    .with_raw(raw)
}

/// Решение 688: отказ продажи по нижнему пределу цены — 21311 «Order price must be greater than min price» и местный отказ
/// order_rules.rs (ниже lowestAsk); числа в них нет. 21310 — верхний предел, не берём. Принимает: ошибку ордера. Ошибок нет.
pub fn low(e: &GatewayError) -> Low {
    let ours = e.code == ErrorCode::PriceOutOfRange && !coded(e, "код 21310");
    if ours { Low::Unnamed } else { Low::No }
}

/// Решение 686: биржа просит уменьшить объём. Error Codes (https://api-docs.poloniex.com/spot/error-code): 21356 «Order size
/// would cause too much price movement. Reduce order size.»; у 21349 «Order value is too large» совета нет — не берём.
/// Принимает: ошибку ордера. Ошибок нет.
pub fn cut_size(e: &GatewayError) -> bool {
    crate::venues::cut_sell::code_in(e, &["21356"])
}

/// Решение 770: на запрос ордера биржа ответила 21301 «Order not found» (Error Codes, https://api-docs.poloniex.com/spot/error-code) — не сбой чтения. Ошибок нет.
pub fn no_order(e: &GatewayError) -> bool {
    e.code == ErrorCode::BadResponse && !e.server_error && e.message.starts_with("Poloniex, код 21301:")
}

/// Решение 770: отказ ордера обмена по существу (шапка файла): меньше минимума, масштаб числа, обслуживание, торговля заморожена или закрыта счёту, объём
/// слишком двигает цену. Остальное — незнакомый код: ордер ищут. Ошибок нет.
pub fn firm(e: &GatewayError) -> bool {
    let codes = [
        "21322", "21330", "21350", "21335", "21336", "21337", "21340", "21341", "21351", "21352", "21353", "21354", "21356",
    ];
    crate::venues::own_id::named(e, "Poloniex, код ", &codes)
}

/// Отказ по операции: ордер — OrderRejected, вывод — WithdrawRejected, остальное — BadResponse. Ошибок нет.
pub fn rejected(op: Op) -> ErrorCode {
    match op {
        Op::Trade => ErrorCode::OrderRejected,
        Op::Withdraw => ErrorCode::WithdrawRejected,
        Op::Create | Op::Other => ErrorCode::BadResponse,
    }
}

/// Ордер или вывод: запрос мог дойти, а ясного итога нет — «результат неизвестен» (OutcomeUnknown, решение 64):
/// ядро такую операцию не повторяет. Остальное — как есть. Ошибок нет.
pub fn unsure(e: GatewayError, op: Op) -> GatewayError {
    if op == Op::Other || !matches!(e.code, ErrorCode::Timeout | ErrorCode::BadResponse) {
        return e;
    }
    // Ревью t165 Н1: у создания адреса отказ биржи (код не из списка → BadResponse) — отказ, а не «итог неизвестен»;
    // неизвестен итог только при таймауте и сбое сервера (Timeout).
    if op == Op::Create && e.code == ErrorCode::BadResponse {
        return e;
    }
    unknown(e, op)
}

/// Деньги могли двинуться → «результат неизвестен» с пояснением. Ошибок нет.
fn unknown(e: GatewayError, op: Op) -> GatewayError {
    let what = match op {
        Op::Trade => "ордер",
        Op::Create => "запрос создания адреса депозита",
        Op::Withdraw | Op::Other => "вывод",
    };
    GatewayError {
        code: ErrorCode::OutcomeUnknown,
        message: format!("{} — {what} мог быть принят, итог не получен", e.message),
        ..e
    }
}

/// Ошибка по HTTP-статусу (тело без понятного code). Принимает: статус, операцию, сырой ответ. Возвращает: GatewayError.
pub fn from_http(status: u16, op: Op, raw: &str) -> GatewayError {
    let (code, text) = match status {
        400 => (
            rejected(op),
            "запрос не принят (HTTP 400; по Authentication — и метка времени дальше 1 с от часов биржи)",
        ),
        401 => (ErrorCode::InvalidCredentials, "ключ не принят (HTTP 401)"),
        403 => (ErrorCode::InsufficientPermissions, "нет доступа (HTTP 403)"),
        408 => (rejected(op), "вышли за recvWindow (HTTP 408)"),
        429 => (ErrorCode::RateLimited, "превышен лимит запросов (HTTP 429)"),
        500..=599 => (
            ErrorCode::Timeout,
            "ошибка на стороне Poloniex (HTTP 5XX) — итог операции неизвестен",
        ),
        _ => (ErrorCode::BadResponse, "непонятный ответ"),
    };
    GatewayError::new(
        code,
        Some(venue()),
        format!("Poloniex: {text}, HTTP {status}"),
    )
    .with_raw(raw)
}

/// Сбой HTTP-обмена: нет связи (Unreachable), ответа нет (Timeout), тело не текст или велико (BadResponse).
pub fn from_fail(
    f: &crate::gateway::http::Fail,
    lim: &crate::gateway::http::Limits,
) -> GatewayError {
    use crate::gateway::http::Fail;
    let code = match f {
        Fail::Connect(_) => ErrorCode::Unreachable,
        Fail::NotText | Fail::TooBig { .. } => ErrorCode::BadResponse,
        _ => ErrorCode::Timeout,
    };
    GatewayError::new(code, Some(venue()), format!("Poloniex: {}", f.text(lim)))
}

/// Сбой обмена по операции с деньгами: всё, кроме «соединение не установлено», — «результат неизвестен».
pub fn fail_for(
    f: &crate::gateway::http::Fail,
    lim: &crate::gateway::http::Limits,
    op: Op,
) -> GatewayError {
    let e = from_fail(f, lim);
    if op == Op::Other || f.not_sent() {
        return e;
    }
    unknown(e, op)
}

/// Что делает: ревью t165 (заход 3, Н-3.1) — ответ HTTP 2xx, который не разобрался (тело не JSON), у создания адреса
/// (Op::Create): биржа запрос приняла и могла создать адрес — это не отказ, а «итог неизвестен» (Timeout → unsure →
/// OutcomeUnknown → addr_create::post_failure = Sent). У прочих операций — как есть. Принимает: ошибку разбора,
/// операцию. Возвращает: ошибку. Ошибок нет.
pub fn ok_unparsed(mut e: GatewayError, op: Op) -> GatewayError {
    if op == Op::Create {
        e.code = ErrorCode::Timeout;
    }
    e
}

/// Ответ не удалось разобрать.
pub fn bad(what: &str, raw: &str) -> GatewayError {
    GatewayError::new(
        ErrorCode::BadResponse,
        Some(venue()),
        format!("Poloniex: непонятный ответ: {what}"),
    )
    .with_raw(raw)
}

/// Площадка Poloniex для ошибок.
fn venue() -> crate::core::types::VenueId {
    crate::core::types::VenueId(ID.to_string())
}
