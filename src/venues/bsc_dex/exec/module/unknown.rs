//! Файл: venues/bsc_dex/exec/module/unknown.rs
//! Что делает: решение 610 (правки критики) — адрес контракта, который создаёт отправка, и что делать человеку, если итог
//! развёртывания исполнителя или заёмщика не установлен (исход неизвестен, узел не ответил при сверке кода). Адрес — по
//! nonce из факта транзакции (Done.chain, GatewayError.tx); факта нет — по nonce места в очереди кошелька.
//! Кто вызывает: exec/executor/{deploy, deploy_text}.rs, exec/flash/deploy.rs, exec/module/deploy.rs (created).
//! От чего зависит: exec/txs.rs (Done), gateway/errors.rs, core/types. Настроек нет.

use alloy_primitives::Address;

use crate::core::types::ChainTx;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::super::txs::Done;

/// Адрес контракта: CREATE(кошелёк, nonce факта `tx`; None — nonce места в очереди `slot`). Ошибок нет.
pub fn created(from: Address, slot: u64, tx: Option<&ChainTx>) -> Address {
    from.create(tx.map_or(slot, |t| t.nonce))
}

/// Что делать человеку: адрес контракта `what` («исполнитель», «заёмщик») и запрет размещать второй. Ошибок нет.
pub fn found_at(what: &str, address: Address) -> String {
    format!("{what}, если транзакция попала в блок, стоит по адресу {address:#x}: не размещайте заново — найдите транзакцию, запишите адрес у кошелька и нажмите «Проверить подключение»")
}

/// Итог отправки с адресом контракта. Принимает: итог txs::send, `what`, (кошелёк, nonce места). Ошибки: ошибка отправки;
/// исход неизвестен — с found_at, прочие — как есть (транзакция не ушла).
pub fn placed(sent: GatewayResult<Done>, what: &str, (from, slot): (Address, u64)) -> GatewayResult<(Done, Address)> {
    match sent {
        Ok(d) => {
            let address = created(from, slot, Some(&d.chain));
            Ok((d, address))
        }
        Err(e) => Err(with_address(e, what, (from, slot))),
    }
}

fn with_address(mut e: GatewayError, what: &str, (from, slot): (Address, u64)) -> GatewayError {
    if e.code == ErrorCode::OutcomeUnknown {
        let address = created(from, slot, e.tx.as_deref());
        e.message = format!("{}; {}", e.message, found_at(what, address));
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_outcome_names_the_future_address() {
        let from = Address::repeat_byte(0xab);
        for what in ["исполнитель", "заёмщик"] {
            let error = |code| with_address(GatewayError::new(code, None, "причина"), what, (from, 7)).message;
            let text = error(ErrorCode::OutcomeUnknown);
            for part in ["причина", what, &format!("{:#x}", from.create(7)), "не размещайте заново"] {
                assert!(text.contains(part), "нет «{part}»: {text}");
            }
            assert_eq!(error(ErrorCode::ChannelRejected), "причина", "транзакция не ушла — адреса нет");
        }
    }
}
