//! Файл: venues/bsc_dex/allow/doubt.rs
//! Что делает: решение 613 (п. 6) — строка журнала dex.allowance, когда исход отзыва разрешения неизвестен: что отзывали,
//! адрес, хеш, причина и что делать. Ответ окну мог уйти вместе с вкладкой — в журнале остаётся.
//! Кто вызывает: allow/revoke.rs. От чего зависит: gateway/errors.rs. Настроек нет.

use alloy_primitives::Address;

use crate::gateway::errors::{ErrorCode, GatewayError};

/// Строка журнала (см. шапку). None — исход известен. Принимает: запись вызова, адрес транзакции, ошибку отправки. Ошибок нет.
pub(super) fn doubt(call: &str, to: Address, e: &GatewayError) -> Option<String> {
    let tx = e.tx.as_ref().map_or_else(|| "нет в ответе".to_string(), |t| t.hash.to_string());
    let todo = "обновите список разрешений: остаток 0 — отозвано, иначе отзовите снова";
    (e.code == ErrorCode::OutcomeUnknown)
        .then(|| format!("Отзыв разрешения {call} на {to:#x} (tx {tx}): исход неизвестен — {}; {todo}", e.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_outcome_goes_to_the_journal_with_what_and_where() {
        let to = Address::repeat_byte(0x5e);
        let e = |code| GatewayError::new(code, None, "квитанции нет");
        let text = doubt("approve(0x1, 0)", to, &e(ErrorCode::OutcomeUnknown)).unwrap();
        for part in ["approve(0x1, 0)", &format!("{to:#x}"), "квитанции нет", "исход неизвестен", "обновите список"] {
            assert!(text.contains(part), "нет «{part}»: {text}");
        }
        assert!(doubt("approve(0x1, 0)", to, &e(ErrorCode::ChannelRejected)).is_none(), "не ушло — записи нет");
    }
}
