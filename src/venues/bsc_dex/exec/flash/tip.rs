//! Файл: venues/bsc_dex/exec/flash/tip.rs
//! Что делает: решение 566, суд «Этап 6 ПРИНЯТ» (а) — Wrap::Flash: атомарные чаевые канала внутри займа. Вариант
//! чаевых (exec/variant_send.rs) у транзакции цикла займа — тот же вызов flash заёмщика с tipTo = получатель канала и
//! tipWei = сумма (msg.value == tipWei, FlashCycle.sol flash): заёмщик в колбэке зовёт executeWithTip{value: tipWei}
//! своего исполнителя v6 (FlashCycle.sol _run; ArbExecutorV6.sol executeWithTip) — чаевые платятся только при
//! успехе всей транзакции, событие ChannelTipPaid испускает исполнитель заёмщика (его и сверяет tip_variants.rs).
//! Допуск (admits): цель транзакции — допущенный заёмщик кошелька окружения с исполнителем v6, пара сверена в этой
//! сессии настроек (flash/onchain.rs — карта сверок, без запросов к узлу), получатель — не кошелёк, не заёмщик и не
//! его исполнитель. Надбавка газа к варианту исполнителя — EXTRA_GAS: вызов исполнителя заёмщиком с ненулевой суммой
//! (G_callvalue = 9 000, Ethereum Yellow Paper, приложение G; адрес исполнителя уже тёплый и существует —
//! G_newaccount не платится); данные flash того же размера (tipTo / tipWei — слова и без чаевых). Факт записи EVM-теста
//! (tests/data/flash_v1_evm_2026-12-17/flash_evm.json, v6: uniswap_v4_tip − uniswap_v4 = 16 402 газа) — в пределе
//! исполнителя (atomic_tip.rs, 90 000) + EXTRA_GAS (тест ниже).
//! Кто вызывает: exec/atomic_tip.rs (capability), exec/variant_send.rs (Plan::prepare, sign_early).
//! От чего зависит: exec/flash/{abi, onchain, mod}.rs, exec/executor/code.rs (Version).
//! Настройки: нет.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use super::super::super::ctx::Ctx;
use super::super::executor::code::Version;
use super::abi::FlashCycle::flashCall;

/// Надбавка газа варианта займа к варианту исполнителя: CALL с суммой заёмщик → исполнитель (G_callvalue).
pub const EXTRA_GAS: u64 = 9_000;

/// Что делает: данные транзакции — вызов flash заёмщика. Ошибок нет.
pub fn is_flash(data: &[u8]) -> bool {
    data.get(..4) == Some(flashCall::SELECTOR.as_slice())
}

/// Что делает: тот же вызов flash с чаевыми (tipTo, tipWei); прочие поля — байт в байт прежние. None — данные не flash.
pub fn with_tip(data: &[u8], to: Address, wei: U256) -> Option<Bytes> {
    let mut c = flashCall::abi_decode(data).ok()?;
    c.tipTo = to;
    c.tipWei = wei;
    Some(c.abi_encode().into())
}

/// Что делает: допуск варианта чаевых займа (см. шапку). Принимает: окружение, цель транзакции, получателя.
/// Возвращает: исполнитель заёмщика (он испускает ChannelTipPaid). Ошибок нет: не допущен — None.
pub fn admits(ctx: &Ctx, target: Address, recipient: Address) -> Option<Address> {
    let (b, x, v) = ctx.borrower()?;
    let wallet = super::onchain::verified(ctx, b)?;
    // Решение 584: v7 — тот же фронт с executeWithTip.
    (b == target && matches!(v, Some(Version::V6 | Version::V7)) && recipient != wallet && recipient != b && recipient != x).then_some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вариант — тот же flash с tipTo/tipWei; не flash — None; факт EVM-записи в пределе надбавки.
    #[test]
    fn flash_variant_keeps_call() {
        let l = super::super::abi::FlashCycle::Loan {
            kind: 3,
            lender: Address::repeat_byte(1),
            token: Address::repeat_byte(2),
            amount: U256::from(10u8),
            maxFee: U256::ZERO,
            deadline: U256::from(99u8),
        };
        let base = flashCall { l, execCall: Bytes::from(vec![7u8; 40]), minProfit: U256::from(3u8), tipTo: Address::ZERO, tipWei: U256::ZERO };
        let data = base.abi_encode();
        assert!(is_flash(&data));
        let to = Address::repeat_byte(9);
        let t = flashCall::abi_decode(&with_tip(&data, to, U256::from(5u8)).unwrap()).unwrap();
        assert_eq!((t.tipTo, t.tipWei, t.minProfit, t.execCall.clone()), (to, U256::from(5u8), base.minProfit, base.execCall.clone()));
        assert_eq!(with_tip(&data, to, U256::ZERO).unwrap().len(), data.len());
        assert!(with_tip(&[0u8; 8], to, U256::ZERO).is_none());
        let rec: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string("tests/data/flash_v1_evm_2026-12-17/flash_evm.json").unwrap()).unwrap();
        let g = |k: &str| rec["gas"]["v6"][k].as_u64().unwrap();
        assert!(g("uniswap_v4_tip") - g("uniswap_v4") <= 90_000 + EXTRA_GAS);
    }
}
