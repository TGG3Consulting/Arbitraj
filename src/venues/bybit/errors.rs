//! Файл: venues/bybit/errors.rs
//! Что делает: перевод ошибок Bybit V5 (HTTP-статус и поле retCode ответа) в единые коды шлюза.
//! Кто вызывает: venues/bybit/reply.rs, rest.rs и файлы адаптера.
//! От чего зависит: venues/band_low.rs, gateway/errors.rs, gateway/http.rs (Fail).
//! Настройки: нет.
//!
//! Коды — по официальной таблице «Error Codes» https://bybit-exchange.github.io/docs/v5/error (разделы HTTP Code, UTA,
//! Spot Trade, Asset) и «Rate Limit Rules» https://bybit-exchange.github.io/docs/v5/rate-limit («403, access too
//! frequent» — бан IP, «retCode 10006 Too many visits!» — лимит UID). Текст причины — retMsg Bybit как есть.
//! Ответ на ордер «асинхронный» (Place Order: «The acknowledgement … indicates that the request was successfully
//! accepted») — серверные сбои у ордера, вывода и перевода дают «итог неизвестен», а не отказ. Сбои обмена —
//! errors_fail.rs (вынесены без изменения логики, решение 263).

use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::venues::band_low::{Low, after, coded, raw_field};

use super::ctx::ID;
pub use super::errors_fail::{fail_for, from_fail};

/// Для какой операции пришла ошибка: от этого зависит единый код у неизвестных кодов Bybit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Ордера (постановка и отмена).
    Trade,
    /// Вывод.
    Withdraw,
    /// Перевод между своими счетами Bybit (FUND → UNIFIED): деньги двигаются — как вывод.
    Move,
    /// Всё остальное (справочники, балансы, проверки, запрос ордера).
    Other,
}

/// Ошибка по полю retCode. Принимает: код, retMsg, операцию, сырой ответ. Возвращает: GatewayError.
pub fn from_code(code: i64, msg: &str, op: Op, raw: &str) -> GatewayError {
    let unified = match code {
        // Ключ и подпись: 10003 «API key is invalid», 10004 «Error sign», 10007 «User authentication failed»,
        // -2015 «(Spot) Your api key has expired», 33004.
        10003 | 10004 | 10007 | -2015 | 33004 => ErrorCode::InvalidCredentials,
        // Время запроса: 10002 «The request time exceeds the time window range», -1 «request expired».
        10002 | -1 => return clock(code, msg, op, raw),
        // Права и блокировки: 10005 «Permission denied», 10008 «Common banned», 10009 «Service Restricted», 10024
        // «Compliance rules triggered», 10027 «Transactions are banned», 10028 «only … unified account users».
        // Решение 253, дополнение t85 (Тигран 11.11), Error Codes → Asset (https://bybit-exchange.github.io/docs/v5/error,
        // сверено 11.11.2026): у вывода 131004 «KYC needed», 131090 «User withdraw has been banned», 131091 «Blocked login
        // status does not allow withdrawals», 131092 «User status is abnormal» — аккаунт (AccountRestricted: алерт
        // «проблема в аккаунте», не ошибка подряд). У других операций — права, как раньше.
        131004 | 131090 | 131091 | 131092 if op == Op::Withdraw => ErrorCode::AccountRestricted,
        10005 | 10008 | 10009 | 10024 | 10027 | 10028 | 131004 | 131090 | 131091 | 131092 => {
            ErrorCode::InsufficientPermissions
        }
        10010 => ErrorCode::IpNotAllowed,
        // Лимиты: 10006 «Too many visits», 429 «high server load», 170005 «Too many new orders», 170222.
        10006 | 429 | 170005 | 170222 => ErrorCode::RateLimited,
        // Баланс: 110004, 110007, 110012 (UTA), 170131 «Balance insufficient», 131212 / 131228 (перевод),
        // 131085 «Withdrawal amount is greater than your availale balance».
        // Решение 166: 131085 у вывода — «(the deplayed withdrawal is triggered)»: задержка вывода, средства временно
        // не выводятся (withdrawable.rs, Get Withdrawable Amount) — WithdrawLocked.
        131085 if op == Op::Withdraw => ErrorCode::WithdrawLocked,
        110004 | 110007 | 110012 | 170131 | 131212 | 131228 | 131085 => {
            ErrorCode::InsufficientBalance
        }
        // Адрес вывода: 131083 «only allowed from address book», 131093 «not in the whitelist», 131066, 131098.
        131083 | 131093 | 131066 | 131098 if op == Op::Withdraw => ErrorCode::InvalidAddress,
        // Решение 253, дополнение t82 (Тигран 10.11), Error Codes → Asset (docs/v5/error.mdx репозитория
        // github.com/bybit-exchange/docs, сверено 11.11.2026): вывод отклонён из-за аккаунта — 131065 «Your KYC
        // information is incomplete», 131084 «Withdraw failed because of Uta Upgrading», 131086 «Withdrawal amount
        // exceeds risk limit (the risk limit of margin trade is triggered)», 131087 «your current account spot risk level
        // is too high, withdrawal is prohibited», 131088 «exceeds the remaining withdrawal limit of your identity
        // verification level», 131089 «User sensitive operation, withdrawal is prohibited within 24 hours», 131094
        // «UserId is not in the whitelist» — AccountRestricted (монета не закрывается, алерт «проблема в аккаунте»).
        131065 | 131084 | 131086 | 131087 | 131088 | 131089 | 131094 if op == Op::Withdraw => {
            ErrorCode::AccountRestricted
        }
        // Дополнение t85 (Тигран 11.11): 131095 «Withdrawl amount exceeds the 24 hour platform limit» — суточный лимит,
        // сбросится сам: WithdrawLimit (площадка на паузу до ручного снятия, core/withdraw_limit_pause.rs).
        131095 if op == Op::Withdraw => ErrorCode::WithdrawLimit,
        // Решение 268 (Тигран 14.11), Error Codes → Spot Trade (https://bybit-exchange.github.io/docs/v5/error): 170193
        // «Buy order price cannot be higher than %s.», 170194 «Sell order price cannot be lower than %s.», 170192 «Order
        // price cannot be higher than %s .», 170371, 170372 («… the price limitation») — цена лимитного ордера вне
        // диапазона биржи (PriceOutOfRange). Только у операции ордера; рыночная продажа код снимает (market_sell.rs).
        // Дополнение 268 (ревью 2): только у операции ордера (Op::Trade); у прочих операций — как до решения 268.
        170192 | 170193 | 170194 | 170371 | 170372 if op == Op::Trade => ErrorCode::PriceOutOfRange,
        // Сервер: 10000 «Server Timeout», 10016 «Server error», 170001, 170007 «Timeout waiting for response from
        // backend server», 170146 «Order creation timeout», 170032, 170234, 131001, 131003, 131200, 131201, 131230.
        // Для ордера, вывода и перевода — итог неизвестен (Timeout → errors::unsure), для остального — недоступно.
        10000 | 10016 | 170001 | 170007 | 170146 | 170032 | 170234 | 131001 | 131003 | 131200
        | 131201 | 131230
            if op != Op::Other =>
        {
            ErrorCode::Timeout
        }
        10000 | 10016 | 170001 | 170007 | 170146 | 170032 | 170234 | 131001 | 131003 | 131200
        | 131201 | 131230 => ErrorCode::Unreachable,
        // Ордер не найден: 110001 «Order does not exist», 170213 «Order does not exist».
        110001 | 170213 => ErrorCode::BadResponse,
        // Решение 263 (Тигран 13.11): 170035 «Submitted to the system for processing!» (Error Codes → Spot Trade) — у
        // ордера не отказ: принят в обработку, итог неизвестен (Timeout → unsure; поиск по orderLinkId — order_state.rs).
        170035 if op == Op::Trade => ErrorCode::Timeout,
        // Решение 770: 170141 «Duplicate clientOrderId», 110072 — ордер с этим своим ID уже есть (https://bybit-exchange.github.io/docs/v5/error).
        170141 | 110072 if op == Op::Trade => ErrorCode::DuplicateOrderId,
        _ => rejected(op),
    };
    let msg = if msg.is_empty() {
        "(без retMsg)"
    } else {
        msg
    };
    let text = format!("Bybit, код {code}: {msg}");
    GatewayError::new(unified, Some(venue()), text).with_raw(raw)
}

/// Решение 688: отказ продажи по нижнему пределу цены (docs/v5/error): 170194 «Sell order price cannot be lower than %s.», 170371
/// «Order price cannot be lower than {}, the price limitation» и местный отказ. «Higher than» — 170192, 170193, 170372 — верхний, не
/// берём. Rejected и Cancelled (исполнено 0) с rejectReason RISK_LIMIT — наш, код прежний (trade.rs). Живых нет. Ошибок нет.
pub fn low(e: &GatewayError) -> Low {
    let zero = matches!(e.code, ErrorCode::OrderRejected | ErrorCode::OrderNotFilled);
    if zero && raw_field(e, "rejectReason").as_deref() == Some(super::trade::RISK_LIMIT) {
        return Low::Unnamed;
    }
    let upper = ["код 170192", "код 170193", "код 170372"].iter().any(|c| coded(e, c));
    let ours = e.code == ErrorCode::PriceOutOfRange && !upper;
    if ours { after(e, "lower than") } else { Low::No }
}

/// Коды «мало денег» и «цена вне предела», которых from_code не выделяет: https://bybit-exchange.github.io/docs/v5/error
const SHORT: [&str; 1] = ["170033"];
const PRICE: [&str; 5] = ["170132", "170133", "110003", "110120", "110121"];

/// Решение 770: отказ ордера обмена по существу (та же страница): время запроса 10002 и −1, минимум, предел, шаг, пара, параметр, «New order rejected» 170210.
/// Коды, чей текст не говорит, что ордер не принят (170149, 10014, 110079, 700021), отказом не считаются: ордер ищут, как и при незнакомом коде. Ошибок нет.
pub fn firm(e: &GatewayError) -> bool {
    let codes = [
        "10002", "-1", "170136", "170140", "110094", "110017", "170124", "170381", "170382", "170341", "170134", "170137", "170148", "170121", "170151", "170157",
        "10029", "170130", "170210",
    ];
    crate::venues::own_id::named(e, "Bybit, код ", &codes)
}

/// Решение 770, только ордер обмена. Код 429 «high server load» — не отказ: принят ли ордер, документы не говорят. «Мало денег» и «цена вне предела» — свои единые
/// коды: от них зависит, какого события ждать. Пауза и обычный ордер — как раньше. Ошибок нет.
pub fn exact(e: GatewayError, req: &crate::core::types::TradeRequest) -> GatewayError {
    let is = |codes: &[&str]| crate::venues::own_id::named(&e, "Bybit, код ", codes);
    let murky = is(&["429"]);
    let own = e.code == ErrorCode::OrderRejected && crate::venues::own_id::fixed(req);
    let code = if own && is(&SHORT) { ErrorCode::InsufficientBalance } else if own && is(&PRICE) { ErrorCode::PriceOutOfRange } else { e.code };
    crate::venues::own_id::vague(GatewayError { code, ..e }, req, murky)
}

/// Код отказа по операции: ордер — OrderRejected, вывод — WithdrawRejected, остальное — BadResponse. Ошибок нет.
fn rejected(op: Op) -> ErrorCode {
    match op {
        Op::Trade => ErrorCode::OrderRejected,
        Op::Withdraw => ErrorCode::WithdrawRejected,
        Op::Move | Op::Other => ErrorCode::BadResponse,
    }
}

/// Время запроса вне окна (Integration Guidance: «server_time - recv_window <= timestamp < server_time + 1000»).
/// Запрос отклонён: у ордера и вывода — отказ (не «итог неизвестен»). Ошибок нет.
fn clock(code: i64, msg: &str, op: Op, raw: &str) -> GatewayError {
    let text = format!(
        "Bybit, код {code}: время запроса вне venue.recv_window_ms — проверьте часы сервера (синхронизация NTP) ({msg})"
    );
    GatewayError::new(rejected(op), Some(venue()), text).with_raw(raw)
}

/// Ордер, вывод или перевод: запрос мог дойти, а ясного итога нет — «результат неизвестен» (OutcomeUnknown,
/// решение 64): ядро такую операцию не повторяет. Остальные ошибки и Op::Other — как есть. Ошибок нет.
pub fn unsure(e: GatewayError, op: Op) -> GatewayError {
    if op == Op::Other || !matches!(e.code, ErrorCode::Timeout | ErrorCode::BadResponse) {
        return e;
    }
    unknown(e, op)
}

/// Деньги могли двинуться → «результат неизвестен» с пояснением. Ошибок нет.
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

/// Ошибка по HTTP-статусу (Error Codes → HTTP Code). 403 — «IP rate limit breached» / регион; 429 — «System level
/// frequency protection»; 401 — ключ; 5XX — сторона Bybit (итог неизвестен у денег). Ошибок нет.
pub fn from_http(status: u16, raw: &str) -> GatewayError {
    let (code, text) = match status {
        401 => (ErrorCode::InvalidCredentials, "неверный ключ (HTTP 401)"),
        403 => (
            ErrorCode::RateLimited,
            "HTTP 403: превышен лимит IP («access too frequent» — ждать не меньше 10 минут) или IP из запрещённого региона",
        ),
        429 => (
            ErrorCode::RateLimited,
            "HTTP 429: защита Bybit от частоты запросов",
        ),
        500..=599 => (
            ErrorCode::Timeout,
            "ошибка на стороне Bybit (HTTP 5XX) — итог операции неизвестен, нужна проверка",
        ),
        _ => (ErrorCode::BadResponse, "непонятный ответ"),
    };
    GatewayError::new(code, Some(venue()), format!("Bybit: {text}, HTTP {status}")).with_raw(raw)
}

/// Ответ не удалось разобрать.
pub fn bad(what: &str, raw: &str) -> GatewayError {
    GatewayError::new(
        ErrorCode::BadResponse,
        Some(venue()),
        format!("Bybit: непонятный ответ: {what}"),
    )
    .with_raw(raw)
}

/// Площадка Bybit для ошибок.
pub(super) fn venue() -> crate::core::types::VenueId {
    crate::core::types::VenueId(ID.to_string())
}
