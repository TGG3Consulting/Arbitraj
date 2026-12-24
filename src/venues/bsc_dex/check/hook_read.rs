//! Файл: venues/bsc_dex/check/hook_read.rs
//! Что делает: решение 617 — чтение отпечатков крючков с узла (вынесено из check/hook_code.rs — правило 200 строк): один
//! eth_call на хеши кода (facts_disk::HASHER подменой кода) и пачка eth_getStorageAt по слотам EIP-1967; только фоном.
//! Кто вызывает: check/{hook_watch, pass_pool}.rs (через hook_code::read), тесты.
//! От чего зависит: check/{hook_code, facts_disk}.rs, node/{rpc, call}.rs, pools/basin_conf.rs (impl_slot).
//! Настройки: dex.verify_batch [площадка] — адресов в одном запросе.

use alloy_primitives::{Address, B256, U256, keccak256};
use serde_json::{Value, json};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::node::{call, rpc};
use super::super::pools::basin_conf::impl_slot;
use super::super::quote::virtual_quoter;
use super::facts_disk;
use super::hook_code::Ident;

alloy::sol! {
    /// OpenZeppelin IBeacon и события EIP-1967 (https://eips.ethereum.org/EIPS/eip-1967).
    interface IProxy {
        event Upgraded(address indexed implementation);
        event BeaconUpgraded(address indexed beacon);
        function implementation() external view returns (address);
    }
}

/// Слот beacon EIP-1967: keccak256("eip1967.proxy.beacon") − 1. Ошибок нет.
pub fn beacon_slot() -> B256 {
    let h = U256::from_be_bytes(keccak256(b"eip1967.proxy.beacon").0);
    B256::from((h - U256::from(1u8)).to_be_bytes::<32>())
}

/// Читает отпечатки крючков с узла (фон). Принимает: окружение, адреса без повторов, блок («latest» или номер в hex).
/// Возвращает: по одному на адрес, в том же порядке. Ошибки: dex.verify_batch не задана, узел — тогда не прочитан никто (снимок прежний).
pub async fn read(ctx: &Ctx, hooks: &[Address], block: &str) -> GatewayResult<Vec<Ident>> {
    let at = virtual_quoter::address();
    let code = facts_disk::hashes_at(ctx, at, hooks, block).await?;
    let size = (ctx.int("dex.verify_batch")? as usize / 2).max(1);
    let mut out = Vec::with_capacity(hooks.len());
    for part in hooks.chunks(size) {
        let reqs: Vec<(&str, Value)> = part
            .iter()
            .flat_map(|h| [impl_slot(), beacon_slot()].map(|s| ("eth_getStorageAt", json!([h, s, block]))))
            .collect();
        let mut words = Vec::with_capacity(reqs.len());
        for r in rpc::batch(ctx, &reqs).await? {
            let raw = r?;
            let w: B256 = serde_json::from_str(raw.get())
                .map_err(|e| ctx.err(ErrorCode::BadResponse, format!("eth_getStorageAt: не слово: {e}")))?;
            words.push(Address::from_word(w));
        }
        out.extend(part.iter().zip(words.chunks(2)).map(|(h, w)| Ident {
            hook: *h,
            code: code.get(h).copied().unwrap_or_default(),
            implementation: w[0],
            beacon: w[1],
            logic: B256::ZERO,
        }));
    }
    for i in out.iter_mut().filter(|i| i.implementation.is_zero() && !i.beacon.is_zero()) {
        i.implementation = match call::view(ctx, i.beacon, &IProxy::implementationCall {}, block).await {
            Ok(a) => a,
            // Beacon не отвечает по ABI или откатился — свойство крючка (он всё равно прокси), не сбой чтения.
            Err(e) if matches!(e.code, ErrorCode::SwapReverted | ErrorCode::BadResponse) => Address::ZERO,
            Err(e) => return Err(e),
        };
    }
    let mut logic: Vec<Address> = out.iter().map(|i| i.implementation).filter(|a| !a.is_zero()).collect();
    logic.sort();
    logic.dedup();
    let logic = facts_disk::hashes_at(ctx, at, &logic, block).await?;
    for i in &mut out {
        i.logic = logic.get(&i.implementation).copied().unwrap_or_default();
    }
    Ok(out)
}
