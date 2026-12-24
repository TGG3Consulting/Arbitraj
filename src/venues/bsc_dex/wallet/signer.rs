//! Файл: venues/bsc_dex/wallet/signer.rs
//! Что делает: ключ кошелька бота из зашифрованных секретов → подписант alloy; адрес кошелька;
//! подпись транзакции и её хеш (считается локально до отправки — research/flow/bsc_send.md, раздел 5).
//! Ключ живёт только в памяти на время подписи и затирается (zeroize); в журнал, ошибки и логи не попадает.
//! Исключение (решение 398): подписант транзакции DEX (exec/txs.rs) держится в задаче слежения (send/track_util.rs
//! Watch::key) до итога её nonce (не дольше send.queue_max_wait_s) — им подписываются отмены; затирается при удалении
//! (ecdsa SigningKey: Drop → zeroize), Debug печатает только адрес (alloy LocalSigner), Watch без Debug/Serialize/Clone.
//! Кто вызывает: wallet/balances.rs, wallet/nonce.rs, wallet/approve.rs, wallet/transfer.rs, exec/*, connection.rs.
//! От чего зависит: ctx.rs, ctx_wallet.rs (кошелёк счёта, секреты), alloy (signer-local, consensus, network, eips).
//! Решение 579 (только сборка с фичей rec579): адрес «только для чтения» записи — wallet/signer_watch.rs.
//! Настройки: нет. Секрет: ключ кошелька счёта (имя — у записи кошелька, решение 132; docs/SECURITY.md).
//!
//! Подпись — EIP-155 (защита от повтора в другой сети: узел BSC принимает по RPC только такие —
//! https://github.com/bnb-chain/bsc/blob/947ba1cb1ef05d4a5f71b738113a3d8b4c16f6b7/internal/ethapi/api.go#L2315-L2324 ),
//! кодирование — EIP-2718 (https://eips.ethereum.org/EIPS/eip-2718), хеш — keccak256 закодированных байт.

use alloy::consensus::{SignableTransaction, TxEnvelope};
use alloy::eips::eip2718::Encodable2718;
use alloy::network::TxSignerSync;
use alloy::signers::local::PrivateKeySigner;
use alloy_primitives::{Address, B256, Bytes, Signature};

use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::settings::accounts::Wallet;

use super::super::ctx::Ctx;

/// Подписанная транзакция: байты для отправки и хеш.
#[derive(Debug, Clone)]
pub struct SignedTx {
    pub raw: Bytes,
    pub hash: B256,
}

/// Подписант кошелька окружения (решение 132: счёт сделки или, без счёта, строка «пробы» — ctx_wallet.rs) из его
/// секрета (64 hex-знака, можно с 0x). Ошибки: SecretsLocked, NotConfigured (кошелька нет, ключ не введён или не в
/// формате ключа — без показа самого ключа); StaleData — адрес в записи ещё не сверен с ключом (решение 622).
pub fn signer(ctx: &Ctx) -> GatewayResult<PrivateKeySigner> {
    // Решение 579 (Р5-Б2): сборка записи с адресом «только для чтения» — подписи нет, секреты не читаются.
    #[cfg(feature = "rec579")]
    if super::signer_watch::address().is_some() {
        return Err(ctx.err(ErrorCode::NotApplicable, "запись: подписи нет"));
    }
    let (w, key) = key(ctx)?;
    // Решение 622: пулы, прочитанные под чужим адресом из записи, ещё не перечитаны — подписи нет (read_address.rs).
    super::read_address::settled(ctx, &w, key.address())?;
    Ok(key)
}

/// Запись кошелька окружения и подписант из его секрета — без условия подписи. Ошибки: как у signer, кроме StaleData.
fn key(ctx: &Ctx) -> GatewayResult<(Wallet, PrivateKeySigner)> {
    let w = ctx.wallet()?;
    let key = ctx.vault.get(&w.secret).map_err(|e| ctx.tag(e))?;
    match key.trim().parse::<PrivateKeySigner>() {
        Ok(k) => Ok((w, k)),
        Err(_) => Err(ctx.err(
            ErrorCode::NotConfigured,
            format!(
                "Кошелёк «{}», секрет {}: это не приватный ключ (нужно 64 шестнадцатеричных знака)",
                w.name, w.secret
            ),
        )),
    }
}

/// Адрес кошелька бота — всегда из ключа. Ошибки: как у key. Чтению пулов до ввода пароля — read_address.rs.
pub fn address(ctx: &Ctx) -> GatewayResult<Address> {
    #[cfg(feature = "rec579")]
    if let Some(a) = super::signer_watch::address() {
        return Ok(a);
    }
    Ok(key(ctx)?.1.address())
}

/// Подписывает транзакцию любого вида (legacy, EIP-1559) ключом кошелька.
/// Принимает: транзакцию с заполненными nonce, газом, chain_id. Возвращает: байты и хеш.
/// Ошибки: как у signer; NotConfigured — счёт не выбран (Ctx::bound); Internal — подпись не удалась (текст alloy, без ключа).
pub fn sign<T>(ctx: &Ctx, tx: T) -> GatewayResult<SignedTx>
where
    T: SignableTransaction<Signature>,
    TxEnvelope: From<alloy::consensus::Signed<T>>,
{
    // Решение 132: подпись — только от кошелька счёта (без счёта — отказ, транзакция не уходит).
    ctx.bound()?;
    sign_with(&signer(ctx)?, tx)
        .map_err(|e| ctx.err(ErrorCode::Internal, format!("Подпись транзакции: {e}")))
}

/// Подпись данным подписантом (без обращения к секретам).
/// Принимает: подписанта, транзакцию. Возвращает: байты EIP-2718 и хеш. Ошибка — текст alloy.
pub fn sign_with<T>(s: &PrivateKeySigner, mut tx: T) -> Result<SignedTx, String>
where
    T: SignableTransaction<Signature>,
    TxEnvelope: From<alloy::consensus::Signed<T>>,
{
    let sig = s
        .sign_transaction_sync(&mut tx)
        .map_err(|e| e.to_string())?;
    let envelope = TxEnvelope::from(tx.into_signed(sig));
    let hash = *envelope.tx_hash();
    Ok(SignedTx {
        raw: Bytes::from(envelope.encoded_2718()),
        hash,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::consensus::TxLegacy;
    use alloy_primitives::{TxKind, U256, address, hex};

    /// Официальный пример EIP-155 (https://eips.ethereum.org/EIPS/eip-155, раздел «Example»):
    /// ключ 0x4646…46, nonce 9, gasPrice 20 gwei, газ 21000, получатель 0x3535…35, 1 ether, chainId 1.
    #[test]
    fn eip155_example() {
        let key: PrivateKeySigner =
            "0x4646464646464646464646464646464646464646464646464646464646464646"
                .parse()
                .unwrap();
        let tx = TxLegacy {
            chain_id: Some(1),
            nonce: 9,
            gas_price: 20_000_000_000,
            gas_limit: 21_000,
            to: TxKind::Call(address!("0x3535353535353535353535353535353535353535")),
            value: U256::from(1_000_000_000_000_000_000u128),
            input: Bytes::new(),
        };
        let signed = sign_with(&key, tx).unwrap();
        assert_eq!(
            hex::encode_prefixed(&signed.raw),
            "0xf86c098504a817c800825208943535353535353535353535353535353535353535880de0b6b3a76400008025a028ef61340bd939bc2195fe537567866003e1a15d3c71ff63e1590620aa636276a067cbe9d8997f761aecb703304b3800ccf555c9f3dc64214b297fb1966a3b6d83"
        );
    }
}
