//! Чистая логика исхода ордера Tristero (суд 23.12.2026), без сети: переводы кошелька из логов, зачёт выплаты и
//! вердикт по (nonce Permit2 свободен?, срок с запасом прошёл?, зачтённая выплата, минимум ордера).
//! Зачёт: перевод входа ровно на сумму ордера от кошелька (транзакция исполнения) и переводы выхода кошельку в той же
//! транзакции или от филлера ордера. Тест — settle_tests.rs на записанной выплате Permit2-ордера (PancakeSwap X, Base).
//! Кто вызывает: recovery.rs. От чего зависит: alloy (Log). Настройки: нет.
use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256, U256, keccak256};

/// Перевод ERC20: (хеш транзакции, от, кому, сумма).
pub(super) type Move = (B256, Address, Address, U256);

/// Что делает: переводы токена кошелька из логов. Принимает: логи, токен, кошелёк, исходящие ли. Ошибок нет.
pub(super) fn moves(logs: &[Log], token: Address, owner: Address, outgoing: bool) -> Vec<Move> {
    let topic = keccak256("Transfer(address,address,uint256)");
    logs.iter()
        .filter_map(|l| {
            let t = l.topics();
            if l.address() != token || t.len() != 3 || t[0] != topic || l.data().data.len() != 32 {
                return None;
            }
            let (f, r) = (Address::from_word(t[1]), Address::from_word(t[2]));
            ((if outgoing { f } else { r }) == owner)
                .then(|| (l.transaction_hash.unwrap_or_default(), f, r, U256::from_be_slice(&l.data().data)))
        })
        .collect()
}

/// Что делает: зачёт исполнения. Возвращает: (транзакция исполнения, выплата кошельку) или None — входа на сумму
/// ордера не уходило.
pub(super) fn credited(out: &[Move], inn: &[Move], amount: U256, filler: Address) -> Option<(B256, U256)> {
    let tx = out.iter().find(|m| m.3 == amount)?.0;
    let got = inn.iter().filter(|m| m.0 == tx || m.1 == filler).fold(U256::ZERO, |a, m| a.saturating_add(m.3));
    Some((tx, got))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Исполнен: транзакция и выплата.
    Filled(B256, U256),
    /// Срок с запасом прошёл, nonce свободен — подпись просрочена.
    NotFilled,
    /// Исход ещё не решён (до срока).
    Wait,
    /// Цепь противоречит ордеру — человеку.
    Conflict(&'static str),
}

/// Что делает: вердикт. Принимает: nonce свободен, срок с запасом прошёл, зачёт, минимум выплаты. Ошибок нет.
pub(super) fn verdict(free: bool, over: bool, paid: Option<(B256, U256)>, min: U256) -> Verdict {
    match (paid, free, over) {
        (Some((tx, got)), false, _) if got >= min => Verdict::Filled(tx, got),
        (Some(_), _, true) => Verdict::Conflict("вход ушёл, но nonce свободен или выход меньше минимума"),
        (Some(_), _, false) => Verdict::Wait,
        (None, true, true) => Verdict::NotFilled,
        (None, false, true) => Verdict::Conflict("nonce использован, перевода входа нет"),
        (None, _, false) => Verdict::Wait,
    }
}
