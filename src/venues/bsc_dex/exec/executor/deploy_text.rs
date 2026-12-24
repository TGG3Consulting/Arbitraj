//! Файл: venues/bsc_dex/exec/executor/deploy_text.rs
//! Что делает: итог развёртывания исполнителя словами — принят ли код по адресу и что делать человеку. Узел не ответил при
//! сверке кода — исполнитель уже в сети: не ошибка без адреса, а итог «не принят» с адресом (решение 610, как у заёмщика).
//! Кто вызывает: exec/executor/deploy.rs. От чего зависит: exec/module/unknown.rs, core/types. Настроек нет.

use alloy_primitives::{Address, B256};

use crate::core::types::TxOutcome;
use crate::gateway::errors::GatewayResult;

use super::super::module::unknown::found_at;

/// Принимает: исход транзакции, сверку кода (Err — узел не ответил), хеш транзакции, адрес, обёртку конструктора.
/// Возвращает: (код совпал, текст). Ошибок нет.
pub fn verdict(outcome: TxOutcome, checked: GatewayResult<bool>, tx: B256, address: Address, wnative: Address) -> (bool, String) {
    let text = match (outcome, checked) {
        (TxOutcome::Included, Ok(true)) => {
            return (
                true,
                format!(
                    "Исполнитель развёрнут: {address:#x} (tx {tx}). Код в сети совпал с репозиторием, обёртка в конструкторе \
                     {wnative:#x}. Адрес записан у кошелька (экран «Маппинг кошельков», решение 132) — маршруты через разные DEX \
                     идут одной транзакцией"
                ),
            );
        }
        (TxOutcome::Included, Ok(false)) => format!(
            "Транзакция {tx} в блоке, но код по адресу {address:#x} не совпал с contracts/out/ArbExecutor.bin-runtime — \
             адрес не использовать, нужна ручная проверка"
        ),
        (TxOutcome::Included, Err(e)) => format!(
            "Исполнитель не принят: транзакция {tx} в блоке, но сверка кода не выполнена ({}) — адрес не записан; {}",
            e.message,
            found_at("исполнитель", address)
        ),
        (o, _) => format!("Развёртывание не состоялось: {o:?}, tx {tx} (контракт по адресу {address:#x} не создан)"),
    };
    (false, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::errors::{ErrorCode, GatewayError};

    #[test]
    fn a_silent_node_after_the_block_keeps_the_address() {
        let (tx, address, wrapped) = (B256::repeat_byte(1), Address::repeat_byte(0xab), Address::repeat_byte(2));
        let of = |outcome, checked| verdict(outcome, checked, tx, address, wrapped);
        let (ok, text) = of(TxOutcome::Included, Err(GatewayError::new(ErrorCode::Timeout, None, "узел не ответил")));
        assert!(!ok);
        for part in ["узел не ответил", &format!("{address:#x}"), "не размещайте заново", &format!("{tx}")] {
            assert!(text.contains(part), "нет «{part}»: {text}");
        }
        assert!(of(TxOutcome::Included, Ok(true)).0);
        assert!(of(TxOutcome::Included, Ok(false)).1.contains("адрес не использовать"));
        let (ok, text) = of(TxOutcome::Reverted, Ok(false));
        assert!(!ok && text.contains("не создан") && !text.contains("не размещайте заново"), "{text}");
    }
}
