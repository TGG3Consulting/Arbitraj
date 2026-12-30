//! Файл: venues/bitget/errors.rs
//! Что делает: перевод ошибок Bitget (HTTP-статус и поле code ответа) в единые коды шлюза.
//! Кто вызывает: reply.rs, rest.rs и файлы адаптера.
//! От чего зависит: venues/band_low.rs, gateway/errors.rs, gateway/http.rs.
//! Настройки: нет.
//!
//! Официально:
//! - HTTP-статусы (Classic → REST API, https://www.bitget.com/docs/classic/rest-api): 400 «Bad Request – Invalid request
//!   format», 401 «Invalid API Key», 403 «You do not have access to the requested resource», 404, 429 «Too many requests,
//!   your requests have been limited», 500 «We had a problem with our server».
//! - Коды тела (https://www.bitget.com/docs/api/error-code — страница помечена «Demo error codes», в ней 7 кодов): 429
//!   «Too many requests», 00001, 00171, 00172, 01001, 01002 (проверка параметров), 11000 «Withdrawal whitelist is
//!   enabled; your account can only withdraw to address-book addresses»; 43118 — дубль clientOid (примеры batch-orders,
//!   раздел Spot → Trade); 40938 — адресная книга вывода, в таблице нет, по живому ответу (решение 220). Полного перечня кодов в документации нет: остальные коды переводятся по HTTP-статусу ответа,
//!   а без него — отказом по операции; текст причины — поле msg ответа Bitget как есть.

use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::venues::band_low::{Low, after, coded};

use super::ctx::ID;

/// Для какой операции пришла ошибка: от неё зависит единый код у отказов и «итог неизвестен».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Ордера.
    Trade,
    /// Вывод.
    Withdraw,
    /// Перевод между своими счетами Bitget (spot ↔ p2p/funding): деньги двигаются — как вывод.
    Move,
    /// Всё остальное (справочники, балансы, проверки, запрос и отмена ордера).
    Other,
}

/// Ошибка по полю code ответа и HTTP-статусу. Принимает: статус, код (строка), msg, операцию, сырой ответ.
/// Возвращает: GatewayError.
pub fn from_code(status: u16, code: &str, msg: &str, op: Op, raw: &str) -> GatewayError {
    let unified = match (status, code) {
        (429, _) | (_, "429") => ErrorCode::RateLimited,
        (401, _) => ErrorCode::InvalidCredentials,
        (403, _) => ErrorCode::InsufficientPermissions,
        // Белый список адресов вывода включён — адрес не в адресной книге (урок 19). Решение 220: 40938 «Your account
        // can only withdraw to addresses in the address book» (HTTP 400) — тот же смысл, что 11000. В официальной
        // таблице кодов (https://www.bitget.com/docs/api/error-code) его НЕТ; основание — живой ответ Bitget на вывод
        // (сделки CHEEMS, AVA, RWA; tests/data/bitget_40938_2026-11-07). Решение 253, дополнение t82 (Тигран 10.11):
        // адрес / белый список — InvalidAddress (монета не закрывается, алерт «проблема в аккаунте»; было
        // WithdrawRejected) при любой операции.
        (_, "11000" | "40938") => ErrorCode::InvalidAddress,
        // Сервер: у денег итог неизвестен.
        (500..=599, _) if op != Op::Other => ErrorCode::Timeout,
        (500..=599, _) => ErrorCode::Unreachable,
        // Решение 268 (Тигран 14.11): 43008, 43009, 43039, 43040, 40815, 40816 — цена ордера вне диапазона биржи
        // (PriceOutOfRange). Коды — по официальной V1-документации (https://bitgetlimited.github.io/apidoc/en/spot/); для
        // v2 в официальной документации кодов нет — по V1-доке; для v2 не подтверждено живым ответом (docs/TASKS.md).
        // Только у операции ордера; рыночная продажа код снимает (market_sell.rs).
        // Дополнение 268 (ревью 2): только у операции ордера (Op::Trade); у прочих операций — как до решения 268.
        (_, "43008" | "43009" | "43039" | "43040" | "40815" | "40816") if op == Op::Trade => {
            ErrorCode::PriceOutOfRange
        }
        // Решение 770: 43118 — дубль clientOid (шапка файла).
        (_, "43118") if op == Op::Trade => ErrorCode::DuplicateOrderId,
        _ => rejected(op),
    };
    let msg = if msg.is_empty() { "(без msg)" } else { msg };
    GatewayError::new(
        unified,
        Some(venue()),
        format!("Bitget, код {code} (HTTP {status}): {msg}"),
    )
    .with_raw(raw)
}

/// Решение 688: отказ продажи по нижнему пределу цены: 43008 «The current order price cannot be less than {0}{1}», 43040 «Minimum
/// price limit exceeded {0}» (https://bitgetlimited.github.io/apidoc/en/spot/) — число в тексте. Что такое {1}, документация не
/// говорит; живых ответов нет. 43009, 43039, 40815 — верхний предел; 40816 — цена ниже лучшего продавца, выше цену ставить
/// бесполезно: не берём. Принимает: ошибку ордера. Ошибок нет.
pub fn low(e: &GatewayError) -> Low {
    if e.code != ErrorCode::PriceOutOfRange {
        return Low::No;
    }
    if coded(e, "код 43008") {
        after(e, "less than")
    } else if coded(e, "код 43040") {
        after(e, "exceeded")
    } else {
        Low::No
    }
}

/// Решение 770: ответы «ордера нет» — 31007 «Order does not exist», 40109 (данные ордера не найдены), 43001 и 45057 «The order does not exist»
/// (https://www.bitget.com/docs/classic/error-code/restapi). К каким запросам коды относятся, страница не говорит, поэтому сами по себе они ничего не доказывают:
/// решает история ордеров (order_state.rs find). Ошибок нет.
pub fn no_order(e: &GatewayError) -> bool {
    e.code == ErrorCode::BadResponse && !e.server_error && ["31007", "40109", "43001", "45057"].iter().any(|c| e.message.starts_with(&format!("Bitget, код {c} (")))
}

/// Коды «мало денег» и «цена вне предела», которых from_code не выделяет: https://www.bitget.com/docs/classic/error-code/restapi
const SHORT: [&str; 3] = ["43012", "50020", "45002"];
const PRICE: [&str; 2] = ["50046", "50047"];

/// Решение 770: отказ ордера обмена по существу (та же страница): минимум, предел, шаг, число ордеров, пара закрыта или не найдена. Дубли clientOid 45034 и
/// 50060 и коды с неясным смыслом (40010, 40725, 45001 и другие) отказом не считаются: ордер ищут. Ошибок нет.
pub fn firm(e: &GatewayError) -> bool {
    let codes = [
        "43006", "43010", "43037", "31022", "45110", "45111", "45114", "43007", "43038", "45112", "45113", "43005", "43028", "45115", "45035",
        "42016", "31019", "31021", "40102", "50024", "50025", "50026", "50027", "50028", "50030", "50065", "45043",
    ];
    crate::venues::own_id::named(e, "Bitget, код ", &codes)
}

/// Решение 770: у ордера обмена «мало денег» и «цена вне предела» — свои единые коды: от них зависит, какого события ждать. У обычного ордера эти ответы, как
/// раньше, OrderRejected. Ошибок нет.
pub fn exact(e: GatewayError, req: &crate::core::types::TradeRequest) -> GatewayError {
    if e.code != ErrorCode::OrderRejected || !crate::venues::own_id::fixed(req) {
        return e;
    }
    let is = |codes: &[&str]| crate::venues::own_id::named(&e, "Bitget, код ", codes);
    let code = if is(&SHORT) { ErrorCode::InsufficientBalance } else if is(&PRICE) { ErrorCode::PriceOutOfRange } else { e.code };
    GatewayError { code, ..e }
}

/// Отказ по операции: ордер — OrderRejected, вывод — WithdrawRejected, остальное — BadResponse. Ошибок нет.
pub fn rejected(op: Op) -> ErrorCode {
    match op {
        Op::Trade => ErrorCode::OrderRejected,
        Op::Withdraw => ErrorCode::WithdrawRejected,
        Op::Move | Op::Other => ErrorCode::BadResponse,
    }
}

/// Ордер, вывод или перевод: запрос мог дойти, а ясного итога нет — «результат неизвестен» (OutcomeUnknown,
/// решение 64): ядро такую операцию не повторяет. Остальное — как есть. Ошибок нет.
pub fn unsure(e: GatewayError, op: Op) -> GatewayError {
    if op == Op::Other || !matches!(e.code, ErrorCode::Timeout | ErrorCode::BadResponse) {
        return e;
    }
    unknown(e, op)
}

/// Деньги могли двинуться → «результат неизвестен» с пояснением. Ошибок нет.
fn unknown(e: GatewayError, op: Op) -> GatewayError {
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

/// Ошибка по HTTP-статусу (тело без понятного code). Принимает: статус, операцию, сырой ответ. Возвращает: GatewayError.
pub fn from_http(status: u16, op: Op, raw: &str) -> GatewayError {
    let (code, text) = match status {
        401 => (ErrorCode::InvalidCredentials, "ключ не принят (HTTP 401)"),
        403 => (
            ErrorCode::InsufficientPermissions,
            "нет доступа к ресурсу (HTTP 403)",
        ),
        429 => (ErrorCode::RateLimited, "превышен лимит запросов (HTTP 429)"),
        500..=599 => (
            ErrorCode::Timeout,
            "ошибка на стороне Bitget (HTTP 5XX) — итог операции неизвестен",
        ),
        400 => (rejected(op), "запрос не принят (HTTP 400)"),
        _ => (ErrorCode::BadResponse, "непонятный ответ"),
    };
    GatewayError::new(
        code,
        Some(venue()),
        format!("Bitget: {text}, HTTP {status}"),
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
    GatewayError::new(code, Some(venue()), format!("Bitget: {}", f.text(lim)))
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

/// Ответ не удалось разобрать.
pub fn bad(what: &str, raw: &str) -> GatewayError {
    GatewayError::new(
        ErrorCode::BadResponse,
        Some(venue()),
        format!("Bitget: непонятный ответ: {what}"),
    )
    .with_raw(raw)
}

/// Площадка Bitget для ошибок.
fn venue() -> crate::core::types::VenueId {
    crate::core::types::VenueId(ID.to_string())
}
