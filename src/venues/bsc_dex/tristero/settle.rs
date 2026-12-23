//! Чистая логика исхода ордера Tristero, без сети (Б1 критики 23.12.2026): транзакция ордера — та, что погасила nonce
//! Permit2 именно этого ордера; выплата считается только в ней. Переводы того же филлера в других транзакциях не
//! засчитываются никогда.
//! Кто вызывает: chain.rs, recovery.rs, settle_tests.rs. От чего зависит: alloy (Log). Настройки: нет.
use alloy::rpc::types::Log;
use alloy_primitives::{Address, B256, U256, keccak256};
use std::future::Future;

/// Что делает: первый блок (lo, hi], где probe стало true (деление пополам). Условие вызова: на lo — нет, на hi — да,
/// обратно не переключается (бит nonceBitmap не сбрасывается, время блоков не убывает). Ошибки: probe.
pub(super) async fn first<E, F, T>(mut lo: u64, mut hi: u64, probe: F) -> Result<u64, E>
where
    F: Fn(u64) -> T,
    T: Future<Output = Result<bool, E>>,
{
    while hi.saturating_sub(lo) > 1 {
        let mid = lo + (hi - lo) / 2;
        if probe(mid).await? { hi = mid } else { lo = mid }
    }
    Ok(hi)
}

/// Перевод ERC20 токена: (транзакция, от, кому, сумма). None — другой токен или не Transfer.
fn transfer(l: &Log, token: Address) -> Option<(B256, Address, Address, U256)> {
    let t = l.topics();
    if l.address() != token || t.len() != 3 || t[0] != keccak256("Transfer(address,address,uint256)") || l.data().data.len() != 32 {
        return None;
    }
    let sum = U256::from_be_slice(&l.data().data);
    Some((l.transaction_hash.unwrap_or_default(), Address::from_word(t[1]), Address::from_word(t[2]), sum))
}

/// Что делает: транзакции, где монета ушла с кошелька в роутер, на любую сумму: у монеты с налогом роутер получает меньше
/// суммы ордера (В11 критики). Перевод нуля монет не двигает, а выпустить его может кто угодно, — не считается. Принимает:
/// логи окна, (монета, кошелёк, роутер). Возвращает: хеши без повторов; какая из них наша — решает nonce (carries).
pub(super) fn candidates(logs: &[Log], (token, owner, router): (Address, Address, Address)) -> Vec<B256> {
    let mut out = vec![];
    for (tx, from, to, sum) in logs.iter().filter_map(|l| transfer(l, token)) {
        if (from, to) == (owner, router) && !sum.is_zero() && !out.contains(&tx) {
            out.push(tx);
        }
    }
    out
}

/// Что делает: несёт ли input транзакции nonce ордера (слово ABI SigPayload.nonce; nonce — 200-битный хеш, случайно не
/// совпадает). Ошибок нет.
pub(super) fn carries(input: &[u8], nonce: U256) -> bool {
    input.windows(32).any(|w| w == nonce.to_be_bytes::<32>())
}

/// Что делает: исполнил ли ордер сам филлер прямым вызовом роутера. Иначе (контракт-посредник) в одной транзакции могут
/// быть два наших ордера, и её выручку делить нечем. Принимает: (от, кому) транзакции, (филлер, роутер) ордера.
pub(super) fn direct((from, to): (Address, Option<Address>), (filler, router): (Address, Address)) -> bool {
    from == filler && to == Some(router)
}

/// Что делает: сколько монеты ушло и сколько валюты пришло кошельку в одной транзакции (за вычетом обратных переводов).
/// Возвращает: None — вернулось больше, чем ушло, или валюты ушло больше, чем пришло.
pub(super) fn payment(logs: &[Log], (src, dst): (Address, Address), owner: Address) -> Option<(U256, U256)> {
    let sum = |token: Address, out: bool| {
        logs.iter()
            .filter_map(|l| transfer(l, token))
            .filter(|(_, from, to, _)| from != to && (if out { *from } else { *to }) == owner)
            .fold(U256::ZERO, |a, m| a.saturating_add(m.3))
    };
    Some((sum(src, true).checked_sub(sum(src, false))?, sum(dst, false).checked_sub(sum(dst, true))?))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Исполнен: выплата в транзакции ордера.
    Filled(U256),
    /// Срок с запасом прошёл, списания ордера не было и уже не будет.
    NotFilled,
    /// Исход ещё не решён.
    Wait,
    /// Монеты списаны, выплаты в той же транзакции нет — человеку.
    NoPayout,
    /// Выплата меньше минимума ордера — человеку.
    Short(U256),
    /// Списана не сумма ордера — человеку.
    OtherDebit(U256),
    /// Списания с nonce ордера нет, но в окне есть перевод монеты роутеру — человеку.
    Stray,
}

/// Что делает: вердикт. Принимает: (срок с запасом прошёл, есть ли в окне неопознанный перевод монеты роутеру),
/// (ушло, пришло) в транзакции ордера, (сумма, минимум) ордера. Nonce погашен, а перевода нет (владелец отменил подпись
/// сам) — тоже «не исполнен»: подпись больше не сработает, монеты на месте (М4 критики). Ошибок нет.
pub(super) fn verdict((over, stray): (bool, bool), paid: Option<(U256, U256)>, (amount, min): (U256, U256)) -> Verdict {
    match paid {
        Some((spent, _)) if spent != amount => Verdict::OtherDebit(spent),
        Some((_, got)) if got.is_zero() => Verdict::NoPayout,
        Some((_, got)) if got < min => Verdict::Short(got),
        Some((_, got)) => Verdict::Filled(got),
        None if !over => Verdict::Wait,
        None if stray => Verdict::Stray,
        None => Verdict::NotFilled,
    }
}
