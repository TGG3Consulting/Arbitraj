//! Файл: venues/mexc/errors.rs
//! Что делает: перевод ошибок MEXC (HTTP-статус и поле code ответа) в единые коды шлюза.
//! Кто вызывает: venues/mexc/rest.rs и файлы адаптера.
//! От чего зависит: gateway/errors.rs.
//! Настройки: нет.
//!
//! Коды — по официальной таблице «Error Code» https://www.mexc.com/api-docs/spot-v3/error-code и разделу «HTTP Return
//! Codes» https://www.mexc.com/api-docs/spot-v3/introduction (403 — WAF, 429 — превышен лимит, «the IP may be banned
//! soon», 418/429 — заголовок Retry-After, «HTTP 5XX codes indicate an issue on the MEXC server side» — сверено 13.11:
//! слов «execution status is UNKNOWN» у MEXC нет). Решение 263 (Тигран 13.11): HTTP 5XX с кодом не из списка ниже — сбой
//! на стороне MEXC: ордер, вывод, перевод — «итог неизвестен» (Timeout → unsure), а не отказ (from_code_http).
//! Текст причины всегда берётся из поля msg ответа MEXC — он виден Тиграну как есть. Сбои обмена — errors_fail.rs.

use crate::gateway::errors::{ErrorCode, GatewayError};

use super::ctx::ID;
pub use super::errors_fail::{fail_for, from_fail};

/// Для какой операции пришла ошибка: от этого зависит единый код у неизвестных кодов MEXC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Ордера.
    Trade,
    /// Вывод.
    Withdraw,
    /// Перевод между своими счетами MEXC (POST /api/v3/capital/transfer): деньги двигаются — как вывод.
    Move,
    /// Всё остальное (справочники, балансы, проверки, отмена и запрос ордера).
    Other,
}

/// Ошибка по полю code ответа MEXC (HTTP-статус не учитывается). Принимает: код, msg, операцию, сырой ответ.
pub fn from_code(code: i64, msg: &str, op: Op, raw: &str) -> GatewayError {
    from_code_http(code, msg, op, raw, None)
}

/// Ошибка по полю code ответа MEXC с HTTP-статусом ответа (reply.rs). Принимает: код, текст msg, операцию, сырой
/// ответ, статус (None — не учитывать). Возвращает: GatewayError.
pub fn from_code_http(
    code: i64,
    msg: &str,
    op: Op,
    raw: &str,
    status: Option<u16>,
) -> GatewayError {
    let server = status.filter(|s| (500..=599).contains(s));
    let unified = match code {
        // Ключ, подпись (Error Code: 10072, 700001, 700002, 602).
        10072 | 700001 | 700002 | 602 => ErrorCode::InvalidCredentials,
        // Время запроса (700003 «Timestamp for this request is outside of the recvWindow», 10073 «invalid
        // Request-Time»): ключ ни при чём — свой текст про часы (решение 118, А-🟠9). Запрос отклонён: у ордера и
        // вывода — отказ (не «итог неизвестен»), у остального — BadResponse.
        700003 | 10073 => return clock(code, msg, op, raw),
        // Права и блок аккаунта (700007, 401, 30020, 70011; 30035 «You have triggered the order limit, please contact
        // us by submitting a ticket», 60005 «your account is abnormal» — решение 118, А-🟡2).
        // Решение 253, дополнение t85 (Тигран 11.11), Error Code (https://www.mexc.com/api-docs/spot-v3/error-code,
        // сверено 11.11.2026): у вывода 60005 «your account is abnormal» — аккаунт (AccountRestricted: алерт «проблема в
        // аккаунте», не ошибка подряд). У других операций — права, как раньше.
        60005 if op == Op::Withdraw => ErrorCode::AccountRestricted,
        700007 | 401 | 30020 | 70011 | 30035 | 60005 => ErrorCode::InsufficientPermissions,
        700006 => ErrorCode::IpNotAllowed,
        // 429 «Too Many Requests» в теле — лимит, как HTTP 429 (решение 118, А-🔴3).
        429 => ErrorCode::RateLimited,
        // Баланс (10101 «does not have enough available balance», 30004 «Insufficient position», 30005 «Oversold»).
        10101 | 30004 | 30005 => ErrorCode::InsufficientBalance,
        // Решение 166: 16021 «Some pre-crediting assets are temporarily unavailable for withdrawal» — средства
        // временно заблокированы для вывода (предварительно зачисленный депозит, deposit_hold.rs). В таблице Error Code
        // кода нет — по живому ответу MEXC на вывод 04.11.2026 (сделка 20261104173851521BABYDOGE).
        16021 if op == Op::Withdraw => ErrorCode::WithdrawLocked,
        // Решение 253, дополнение t82 (Тигран 10.11), Error Code (https://www.mexc.com/api-docs/spot-v3/error-code,
        // сверено 11.11.2026): 10212 «This withdrawal address is not on the commonly used address list or has been
        // invalidated» — адрес (InvalidAddress); 157005 «Withdrawal is currently locked by withdrawal protection» (по
        // описанию — защита после смены пароля, 2FA или адресов), 10265 «Due to risk control, withdrawal is unavailable»
        // (описание: проверить действия аккаунта), 10098 «risk control system detected abnormal», 730100 «Unusual user
        // status» — аккаунт (AccountRestricted): монета не закрывается, алерт «проблема в аккаунте».
        10212 if op == Op::Withdraw => ErrorCode::InvalidAddress,
        157005 | 10265 | 10098 | 730100 if op == Op::Withdraw => ErrorCode::AccountRestricted,
        // 11444 «This feature is temporarily unavailable…» — однозначный отказ (решение 118, А-🟡3): у ордера и вывода
        // — отказ, а не «итог неизвестен».
        11444 if op == Op::Trade => ErrorCode::OrderRejected,
        11444 if op == Op::Withdraw => ErrorCode::WithdrawRejected,
        // Сервер занят: для ордера и вывода итог неизвестен (Timeout — нужна проверка), для остального — недоступно.
        500 | 503 | 504 | 20002 | 11444 if op != Op::Other => ErrorCode::Timeout,
        500 | 503 | 504 | 20002 | 11444 => ErrorCode::Unreachable,
        // Решение 268 (Тигран 14.11): 30087 «Order price exceeds allowed range» — цена лимитного ордера вне коридора
        // биржи (PriceOutOfRange). В таблице Error Code кода нет — по живому ответу MEXC на ордер продажи 13.11.2026
        // (FAR, bsc_dex → mexc: {"msg":"Order price exceeds allowed range","code":30087},
        // tests/data/mexc_price_range_2026-11-13/order_30087.json). Правило коридора — exchangeInfo, фильтр PERCENT_PRICE_BY_SIDE: sell «orderPrice
        // >= lastPrice * (1 - askMultiplierDown)», buy «orderPrice <= lastPrice * (1 + bidMultiplierUp)»
        // (https://www.mexc.com/api-docs/spot-v3/market-data-endpoints/exchange-information). Пробный ордер (Op::Other) —
        // по сырому ответу (probe_price_range, order_rules.rs); рыночная продажа код снимает (market_sell.rs).
        // Дополнение 268 (ревью A1): только без HTTP 5XX — при 5XX («issue on the MEXC server side», решение 263) ответ
        // с этим кодом, как любой код не из списка, — «итог неизвестен» (ветки ниже), а не отказ.
        // Дополнение 268 (ревью 2): только у операции ордера (Op::Trade); у прочих операций — как до решения 268.
        30087 if server.is_none() && op == Op::Trade => ErrorCode::PriceOutOfRange,
        // Ордер не найден (-2011 «Unknown order sent»).
        -2011 => ErrorCode::BadResponse,
        // Решение 263: код не из списка при HTTP 5XX («issue on the MEXC server side») — как «сервер занят» выше.
        _ if server.is_some() && op != Op::Other => ErrorCode::Timeout,
        _ if server.is_some() => ErrorCode::Unreachable,
        _ => rejected(op),
    };
    let msg = if msg.is_empty() { "(без msg)" } else { msg };
    let http = server.map(|s| format!(" (HTTP {s})")).unwrap_or_default();
    let text = format!("MEXC, код {code}{http}: {msg}");
    GatewayError::new(unified, Some(venue()), text).with_raw(raw)
}

/// Решение 268 (дополнение, ревью 2): отказ ПРОБНОГО ордера (POST /api/v3/order/test идёт как Op::Other — код ордера
/// по операции ему не присваивается) — 30087 «цена вне коридора» по сырому ответу ({"code": 30087, …}). Зовёт
/// order_rules.rs — только для BadResponse (при HTTP 5XX у Op::Other код другой — Unreachable). Возвращает: да / нет
/// (сырого ответа нет или он не разбирается — нет). Ошибок нет.
pub fn probe_price_range(e: &GatewayError) -> bool {
    let v: Option<serde_json::Value> = e.raw.as_deref().and_then(|r| serde_json::from_str(r).ok());
    v.and_then(|v| v.get("code")?.as_i64()) == Some(30087)
}

/// Решение 770: на запрос ордера биржа ответила −2011 «Unknown order sent» (https://www.mexc.com/api-docs/spot-v3/error-code) — не сбой чтения. Ошибок нет.
pub fn no_order(e: &GatewayError) -> bool {
    e.code == ErrorCode::BadResponse && !e.server_error && crate::venues::own_id::named(e, "MEXC, код ", &["-2011"])
}

/// Решение 770: на запрос ордера биржа ответила другим своим кодом (own_id.rs told; 700003, 10073 — время запроса): есть ли ордер, он не говорит. Ошибок нет.
pub fn told(e: &GatewayError) -> bool {
    crate::venues::own_id::told(e, "MEXC, код ", &["700003", "10073"])
}

/// Код отказа по операции: ордер — OrderRejected, вывод — WithdrawRejected, остальное — BadResponse. Ошибок нет.
fn rejected(op: Op) -> ErrorCode {
    match op {
        Op::Trade => ErrorCode::OrderRejected,
        Op::Withdraw => ErrorCode::WithdrawRejected,
        Op::Move | Op::Other => ErrorCode::BadResponse,
    }
}

/// Время запроса вне recvWindow (700003, 10073): правило из введения документации — «if (timestamp < (serverTime +
/// 1000) && (serverTime - timestamp) <= recvWindow)». Принимает: код, msg, операцию, сырой ответ. Ошибок нет.
fn clock(code: i64, msg: &str, op: Op, raw: &str) -> GatewayError {
    let text = format!(
        "MEXC, код {code}: время запроса вне recvWindow — проверьте часы сервера (синхронизация времени) ({msg})"
    );
    GatewayError::new(rejected(op), Some(venue()), text).with_raw(raw)
}

/// Решение 770: отказ ордера обмена по существу (https://www.mexc.com/api-docs/spot-v3/error-code): время запроса 700003 и 10073, минимум, предел, знаки и сумма, пара, запрет торговли, параметры. 730000 (причина не названа), 30010 (нет цены) и 30025 (нет встречной)
/// не говорят, что ордер не принят: его ищут, как и при незнакомом коде. 11444 на странице не разобран: отказ по существу — решение 118, живой ответ «This feature is
/// temporarily unavailable…» (from_code). Ошибок нет.
pub fn firm(e: &GatewayError) -> bool {
    let codes = [
        "700003", "10073", "11444", "30002", "30003", "30029", "30032", "10096", "10097", "10095", "10102", "10007", "30014", "30021", "30000", "30001", "30016",
        "30018", "30019", "30027", "30028", "30041", "33333", "44444", "700004", "700005", "700008",
    ];
    crate::venues::own_id::named(e, "MEXC, код ", &codes)
}

/// Ордер, вывод или перевод: запрос мог дойти, а ясного итога нет — «результат неизвестен» (OutcomeUnknown,
/// решение 64): ядро такую операцию не повторяет. Остальные ошибки и Op::Other — как есть. Ошибок нет.
pub fn unsure(e: GatewayError, op: Op) -> GatewayError {
    if op == Op::Other || !matches!(e.code, ErrorCode::Timeout | ErrorCode::BadResponse) {
        return e;
    }
    unknown(e, op)
}

/// Деньги могли двинуться → «результат неизвестен» с пояснением. Принимает: ошибку, операцию. Ошибок нет.
pub(super) fn unknown(e: GatewayError, op: Op) -> GatewayError {
    let what = match op {
        Op::Trade => "ордер",
        Op::Move => "перевод между счетами",
        _ => "вывод",
    };
    GatewayError {
        code: ErrorCode::OutcomeUnknown,
        message: format!("{} — {what} мог быть принят, итог не получен", e.message),
        ..e
    }
}

/// Ошибка по HTTP-статусу. 403 — WAF; 418/429 — лимит (дальше — бан IP от 2 минут до 3 суток: «Continuing to exceed
/// limits after receiving 429 will result in an IP ban»), с Retry-After в тексте, если он пришёл; 5XX — сторона MEXC.
/// Принимает: статус, сырой ответ, Retry-After в секундах. Возвращает: GatewayError.
pub fn from_http(status: u16, raw: &str, retry_after_s: Option<u64>) -> GatewayError {
    let (code, text) = match status {
        401 => (ErrorCode::InvalidCredentials, "неверный ключ (HTTP 401)"),
        403 => (
            ErrorCode::InsufficientPermissions,
            "WAF MEXC отклонил запрос (HTTP 403)",
        ),
        418 => (
            ErrorCode::RateLimited,
            "IP заблокирован за превышение лимита (HTTP 418) — прекратить запросы, ждать Retry-After",
        ),
        429 => (
            ErrorCode::RateLimited,
            "превышен лимит запросов (HTTP 429) — дальше бан IP; ждать Retry-After",
        ),
        500..=599 => (
            ErrorCode::Timeout,
            "ошибка на стороне MEXC (HTTP 5XX) — итог операции неизвестен, нужна проверка",
        ),
        _ => (ErrorCode::BadResponse, "непонятный ответ"),
    };
    let wait = retry_after_s
        .map(|s| format!(", Retry-After {s} с — запросы к MEXC не отправляются до его истечения"))
        .unwrap_or_default();
    GatewayError::new(
        code,
        Some(venue()),
        format!("MEXC: {text}, HTTP {status}{wait}"),
    )
    .with_raw(raw)
}

/// Ответ не удалось разобрать.
pub fn bad(what: &str, raw: &str) -> GatewayError {
    GatewayError::new(
        ErrorCode::BadResponse,
        Some(venue()),
        format!("MEXC: непонятный ответ: {what}"),
    )
    .with_raw(raw)
}

/// Площадка MEXC для ошибок.
pub(super) fn venue() -> crate::core::types::VenueId {
    crate::core::types::VenueId(ID.to_string())
}
