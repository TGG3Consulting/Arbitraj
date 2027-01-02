//! Файл: venues/bingx/errors.rs
//! Что делает: перевод ошибок BingX (HTTP-статус и поле code ответа) в единые коды шлюза.
//! Кто вызывает: venues/bingx/rest.rs.
//! От чего зависит: venues/band_low.rs, gateway/errors.rs.
//! Настройки: нет.
//!
//! Коды — по официальной документации: «Error Code Reference»
//! https://bingx-api.github.io/docs-v3/#/en/Quick%20Start/Error%20Code%20Reference
//! и https://github.com/BingX-API/api-ai-skills/blob/main/skills/references/error-codes.md
//! Текст причины всегда берётся из поля msg ответа BingX — он виден Тиграну как есть.

use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::venues::band_low::{Low, after};

use super::ctx::ID;

/// Для какой операции пришла ошибка: от этого зависит единый код у неизвестных кодов BingX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Ордера.
    Trade,
    /// Вывод.
    Withdraw,
    /// Перевод между своими счетами BingX (фондовый → спот, решение 102): деньги двигаются — как вывод, итог
    /// без ответа неизвестен, повтора и резервного адреса нет.
    Move,
    /// Всё остальное (справочники, балансы, проверки).
    Other,
}

/// Ошибка по полю code ответа BingX.
/// Принимает: код, текст msg, операцию, сырой ответ. Возвращает: GatewayError.
pub fn from_code(code: i64, msg: &str, op: Op, raw: &str) -> GatewayError {
    let unified = match code {
        100001 | 100412 | 100413 => ErrorCode::InvalidCredentials,
        100004 => ErrorCode::InsufficientPermissions,
        100419 => ErrorCode::IpNotAllowed,
        100410 => ErrorCode::RateLimited,
        100202 => ErrorCode::InsufficientBalance,
        100437 if op == Op::Withdraw && deposit_confirmation_pending(msg) => {
            ErrorCode::WithdrawLocked
        }
        // Решение 253, дополнение t82 (Тигран 10.11), error-codes.md (github.com/BingX-API/api-ai-skills,
        // skills/references/error-codes.md, сверено 11.11.2026): 100403 «The current account is not the main account»
        // (Account / Wallet), 100441 «Account is abnormal or advanced identity verification is required» (Spot) — у
        // вывода аккаунт (AccountRestricted). Кодов «адрес / белый список» у вывода в таблице нет.
        100403 | 100441 if op == Op::Withdraw => ErrorCode::AccountRestricted,
        // Решение 268 (Тигран 14.11), Spot Error Codes (https://github.com/BingX-API/api-ai-skills/blob/main/skills/
        // references/error-codes.md): 100440 «Order price deviates too much from market price, triggering price
        // protection. Adjust the price.» — цена лимитного ордера вне диапазона биржи (PriceOutOfRange). Только у операции
        // ордера; рыночная продажа код снимает (market_sell.rs).
        // Дополнение 268 (ревью 2): только у операции ордера (Op::Trade); у прочих операций — как до решения 268.
        100440 if op == Op::Trade => ErrorCode::PriceOutOfRange,
        // «Система занята / запрос не выполнен»: для ордера и вывода итог неизвестен — Timeout
        // (нужна проверка), для остального — площадка недоступна.
        100500 if op != Op::Other => ErrorCode::Timeout,
        100500 => ErrorCode::Unreachable,
        _ => match op {
            Op::Trade => ErrorCode::OrderRejected,
            Op::Withdraw => ErrorCode::WithdrawRejected,
            Op::Move | Op::Other => ErrorCode::BadResponse,
        },
    };
    let text = format!("BingX, код {code}: {msg}");
    GatewayError::new(unified, Some(venue()), text).with_raw(raw)
}

/// Решение 688: отказ продажи по нижнему пределу цены — 100440. Число — в тексте («minEntrustPriceDiverge:0.003025», запись
/// tests/data/deod_2026-12-23); «deviates too much…» справочника числа не даёт. «to high» — верхний (предположение: записи нет), не берём.
pub fn low(e: &GatewayError) -> Low {
    let ours = e.code == ErrorCode::PriceOutOfRange && !e.message.contains("to high");
    if ours { after(e, "minEntrustPriceDiverge:") } else { Low::No }
}

/// 100437 также приходит для суммы меньше минимума. Удержание узнаём по сообщению.
fn deposit_confirmation_pending(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("deposit that has not been completed")
        && message.contains("after the deposit is fully confirmed on the blockchain")
}

/// Решение 770: отказ ордера обмена по существу (таблица — как в from_code): 100441 — счёт ограничен, 100421 — пара, число ордеров или время запроса, 100490 — пара
/// отключена, 101402 — нет права на пару, 100400 — неверный параметр. Спрашивают только об ответе на создание ордера: на вопрос об ордере тот же 100400 значит и
/// «такого нет», и «прошло 2 часа» и ничего не доказывает. 100503 и 100204 не говорят, что ордер не принят: его ищут, как и при незнакомом коде. Ошибок нет.
pub fn firm(e: &GatewayError) -> bool {
    crate::venues::own_id::named(e, "BingX, код ", &["100441", "100421", "100490", "101402", "100400"])
}

/// Ордер или вывод: запрос мог дойти до BingX, а ясного итога нет (нет ответа, ответ не дочитан или непонятен,
/// HTTP 504) — «результат неизвестен» (OutcomeUnknown, решение 64): ядро не повторяет такую операцию ни при каких
/// правилах шлюза (core/rules_apply.rs) — стартовое правило Тиграна «отправлен и не исполнился — больше не пробуем».
/// Остальные ошибки и операции Op::Other — как есть. Принимает: ошибку, операцию. Возвращает: ошибку. Ошибок нет.
pub fn unsure(e: GatewayError, op: Op) -> GatewayError {
    if op == Op::Other || !matches!(e.code, ErrorCode::Timeout | ErrorCode::BadResponse) {
        return e;
    }
    unknown(e, op)
}

/// Ордер или вывод → «результат неизвестен» с пояснением в тексте. Принимает: ошибку, операцию. Ошибок нет.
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

/// Ошибка по HTTP-статусу (когда тело не в формате BingX).
/// 418 — IP заблокирован после превышения лимита; 429 — слишком частые запросы.
pub fn from_http(status: u16, raw: &str) -> GatewayError {
    let (code, text) = match status {
        401 => (
            ErrorCode::InvalidCredentials,
            "неверный API-ключ (HTTP 401)",
        ),
        403 => (ErrorCode::InsufficientPermissions, "нет доступа (HTTP 403)"),
        418 => (
            ErrorCode::RateLimited,
            "IP заблокирован за превышение лимита запросов (HTTP 418) — прекратить запросы и ждать",
        ),
        429 => (ErrorCode::RateLimited, "слишком частые запросы (HTTP 429)"),
        504 => (
            ErrorCode::Timeout,
            "шлюз BingX не дождался ответа (HTTP 504) — результат нужно проверить",
        ),
        _ => (ErrorCode::BadResponse, "непонятный ответ"),
    };
    GatewayError::new(code, Some(venue()), format!("BingX: {text}, HTTP {status}")).with_raw(raw)
}

/// Сбой HTTP-обмена (gateway/http.rs) с правдивой причиной: нет связи, нет ответа за срок, ответ не дочитан.
/// Принимает: сбой, сроки. Возвращает: GatewayError (Unreachable — соединение не установлено; Timeout — запрос мог
/// дойти, ответа целиком нет; BadResponse — тело не UTF-8 или больше предела).
pub fn from_fail(
    f: &crate::gateway::http::Fail,
    lim: &crate::gateway::http::Limits,
) -> GatewayError {
    use crate::gateway::http::Fail;
    // Unreachable — только «соединение не установлено» (запрос точно не дошёл); дошёл, а ответа целиком нет —
    // Timeout: ордер мог исполниться, итог проверяется (trade.rs, order_state.rs), не «не отправлено».
    let code = match f {
        Fail::Connect(_) => ErrorCode::Unreachable,
        Fail::NotText | Fail::TooBig { .. } => ErrorCode::BadResponse,
        _ => ErrorCode::Timeout,
    };
    GatewayError::new(code, Some(venue()), format!("BingX: {}", f.text(lim)))
}

/// Сбой обмена по операции: ордер или вывод (Op::Trade, Op::Withdraw) при любом сбое, кроме «соединение не
/// установлено» (Fail::Connect — запрос точно не ушёл), — «результат неизвестен» (OutcomeUnknown, решение 64): запрос
/// мог дойти до BingX и исполниться, в том числе при недочитанном, слишком большом или не UTF-8 ответе. Код задаётся
/// по виду сбоя, а не по коду from_fail. Принимает: сбой, сроки, операцию. Возвращает: GatewayError. Ошибок нет.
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
        format!("BingX: непонятный ответ: {what}"),
    )
    .with_raw(raw)
}

/// Идентификатор площадки для ошибок.
fn venue() -> crate::core::types::VenueId {
    crate::core::types::VenueId(ID.to_string())
}

#[cfg(test)]
mod withdraw_tests {
    use super::*;

    #[test]
    fn bingx_distinguishes_deposit_hold_from_withdrawal_minimum() {
        let pending = "You have a deposit that has not been completed. To ensure your funds are secure, withdrawals will only be allowed after the deposit is fully confirmed on the blockchain. Please try again later.";
        let minimum = "The withdrawal amount is lower than the minimum limit. Please re-enter.";
        assert_eq!(
            from_code(100437, pending, Op::Withdraw, "").code,
            ErrorCode::WithdrawLocked
        );
        assert_eq!(
            from_code(100437, minimum, Op::Withdraw, "").code,
            ErrorCode::WithdrawRejected
        );
        assert_eq!(
            from_code(100437, pending, Op::Trade, "").code,
            ErrorCode::OrderRejected
        );
    }
}
