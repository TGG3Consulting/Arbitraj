//! Файл: venues/bsc_dex/check/facts_hashes.rs
//! Что делает: решение 583 (часть A, Н2) — хэши кода контрактов (вынесено из check/facts_disk.rs без изменений, решение 631):
//! EXTCODEHASH различных адресов одним eth_call с подменой кода (stateOverride, как check/simulate.rs) на адресе кошелька
//! «пробы» (hashes) или на данном адресе и блоке (hashes_at, решение 617); частями по dex.verify_batch; запросы — в классе
//! очереди вызывающего (Check).
//! Кто вызывает: check/facts_restore.rs, check/facts_writer.rs, check/hook_code.rs — через check/facts_disk.rs.
//! От чего зависит: node/rpc.rs, wallet/signer.rs. Настройки: dex.verify_batch [площадка].

use std::collections::BTreeMap;

use alloy_primitives::{Address, B256, Bytes};
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;

/// Код, который для каждого 32-байтного слова calldata (адрес) кладёт EXTCODEHASH в память и возвращает всё:
/// PUSH1 0; loop: JUMPDEST DUP1 CALLDATASIZE GT ISZERO PUSH1 end JUMPI DUP1 CALLDATALOAD EXTCODEHASH DUP2 MSTORE
/// PUSH1 32 ADD PUSH1 loop JUMP; end: JUMPDEST PUSH1 0 RETURN (EVM, опкоды — ethereum.org/developers/docs/evm/opcodes).
pub const HASHER: &str = "0x60005b8036111560155780353f81526020016002565b6000f3";

/// EXTCODEHASH адресов: один eth_call с подменой кода на часть (dex.verify_batch адресов). Принимает: окружение,
/// адреса. Возвращает: адрес → хэш. Ошибки: настройка, ключ кошелька «пробы», узел, не тот размер ответа.
pub async fn hashes(ctx: &Ctx, list: &[Address]) -> GatewayResult<BTreeMap<Address, B256>> {
    if list.is_empty() {
        return Ok(BTreeMap::new());
    }
    hashes_at(ctx, super::super::wallet::signer::address(ctx)?, list, "latest").await
}

/// То же с подменой кода на адресе `at` и на блоке (решение 617: check/hook_code.rs — без ключа). Ошибки: как hashes, кроме ключа.
pub async fn hashes_at(ctx: &Ctx, at: Address, list: &[Address], block: &str) -> GatewayResult<BTreeMap<Address, B256>> {
    let size = ctx.int("dex.verify_batch")? as usize;
    let mut out = BTreeMap::new();
    for part in list.chunks(size.max(1)) {
        let call = json!({ "to": at, "input": Bytes::from(calldata(part)) });
        let over = json!({ (at.to_string()): { "code": HASHER } });
        let got: Bytes = super::super::node::rpc::call(ctx, "eth_call", json!([call, block, over])).await?;
        let Some(words) = decode(part.len(), &got) else {
            let why = format!("EXTCODEHASH: ответ {} байт на {} адресов", got.len(), part.len());
            return Err(ctx.err(crate::gateway::errors::ErrorCode::BadResponse, why));
        };
        out.extend(part.iter().copied().zip(words));
    }
    Ok(out)
}

/// Вход HASHER: адреса словами по 32 байта. Ошибок нет.
pub fn calldata(list: &[Address]) -> Vec<u8> {
    list.iter().flat_map(|a| a.into_word().0).collect()
}

/// Ответ HASHER: по слову на адрес; длина не та — None. Принимает: число адресов, ответ. Ошибок нет.
pub fn decode(n: usize, got: &[u8]) -> Option<Vec<B256>> {
    (got.len() == n * 32).then(|| got.chunks(32).map(B256::from_slice).collect())
}
