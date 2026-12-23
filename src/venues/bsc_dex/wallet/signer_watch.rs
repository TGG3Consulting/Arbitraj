//! Файл: venues/bsc_dex/wallet/signer_watch.rs (только сборка с фичей `rec579`)
//! Что делает: решение 579, этап 2 (проект рев.6, заметки судьи — nocex/design.md §11, Р5-Б2) — адрес кошелька «только
//! для чтения» бинарника записи tests/rec579.rs: адрес задаёт сам бинарник (из ARB_REC_WALLET), ключа нет. При заданном
//! адресе wallet/signer.rs: `signer()` — сразу Err(NotApplicable «запись: подписи нет»), секреты не читаются; `address()`
//! — этот адрес; `sign()` зовёт `signer()` — подпись невозможна (тест ниже). Обычная сборка бота этого кода не содержит
//! (cfg), main.rs сборки с фичей не запускает бота.
//! Кто вызывает: wallet/signer.rs, tests/rec579.rs (set).
//! От чего зависит: alloy_primitives (Address).
//! Настройки: нет.

use std::sync::OnceLock;

use alloy_primitives::Address;

/// Адрес записи (один на процесс).
static WATCH: OnceLock<Address> = OnceLock::new();

/// Что делает: задаёт адрес «только для чтения». Принимает: адрес. Паника — адрес уже задан другим (это запись).
pub fn set(a: Address) {
    let got = *WATCH.get_or_init(|| a);
    assert_eq!(got, a, "запись: адрес кошелька уже задан другим");
}

/// Что делает: адрес записи, если задан. Ошибок нет.
pub fn address() -> Option<Address> {
    WATCH.get().copied()
}

#[cfg(test)]
mod tests {
    use alloy::consensus::TxLegacy;
    use alloy_primitives::{Bytes, TxKind, U256, address};

    use crate::gateway::errors::ErrorCode;
    use crate::venues::bsc_dex::settings_epoch::tests::ctx;

    /// Р5-Б2: при заданном адресе подписи нет — sign() отказ NotApplicable, address() — адрес записи.
    #[tokio::test]
    async fn sign_refused_address_read_only() {
        let a = address!("0x1111111111111111111111111111111111111111");
        super::set(a);
        let c = ctx("rec579-signer").await.with_account("rec");
        assert_eq!(super::super::signer::address(&c).unwrap(), a);
        let tx = TxLegacy {
            chain_id: Some(56),
            nonce: 0,
            gas_price: 1,
            gas_limit: 21_000,
            to: TxKind::Call(a),
            value: U256::ZERO,
            input: Bytes::new(),
        };
        let e = super::super::signer::sign(&c, tx).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotApplicable, "{}", e.message);
        assert!(super::super::signer::signer(&c).is_err());
    }
}
