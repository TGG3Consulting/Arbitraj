//! Проверяет фактические привязки proxy и private immutable по закреплённому EIP-1898 blockHash.
use super::{abi_woo, pmm_profile::Profile};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::venues::bsc_dex::{ctx::Ctx, node::rpc};
use alloy_primitives::{Address, B256, Bytes, keccak256};
use futures_util::future::try_join_all;
use serde_json::{Value, json};

fn code_matches(code: &[u8], expected: B256, immutables: &[(usize, Address)]) -> bool {
    !code.is_empty()
        && keccak256(code) == expected
        && immutables.iter().all(|&(n, role)| {
            n.checked_sub(1).and_then(|i| code.get(i)) == Some(&0x7f)
                && n.checked_add(32).and_then(|end| code.get(n..end))
                    == Some(role.into_word().as_slice())
        })
}

/// Что делает: сверяет код ролей PMM (keccak256 + PUSH32 immutable) и слоты реализации EIP-1967 на одном блоке.
/// Принимает: профиль, окружение, EIP-1898 тег. Ошибки: узел; NotApplicable с фактическим и ожидаемым значением —
/// текст уходит в журнал пула и в уведомление dex.pool_unread (pool_fail_note.rs), так смена реализации владельцем
/// видна сразу с новым адресом и хешем для сверки; отдельное сообщение владельцу — impl_change.rs (решение 628).
pub(super) async fn verify(p: &Profile, ctx: &Ctx, tag: &Value) -> GatewayResult<()> {
    let wrong = |what: String| {
        ctx.err(
            ErrorCode::NotApplicable,
            format!("PMM: {what} — расходится с настройками на каноническом блоке, торговля по DEX остановлена"),
        )
    };
    let codes = p.code.iter().copied().map(|(addr, expected)| async move {
        let code: Bytes = rpc::call(ctx, "eth_getCode", json!([addr, tag])).await?;
        let immutables = if addr == p.pool {
            p.immutables.as_slice()
        } else {
            &[]
        };
        if !code_matches(&code, expected, immutables) {
            return Err(wrong(format!(
                "код {addr:#x}: keccak256 {:#x} ({} байт), ожидался {expected:#x} (dex.pmm_runtime_hashes)",
                keccak256(&code),
                code.len()
            )));
        }
        Ok(())
    });
    let slots = p
        .proxies
        .iter()
        .copied()
        .map(|(proxy, implementation)| async move {
            let word: B256 = rpc::call(
                ctx,
                "eth_getStorageAt",
                json!([proxy, abi_woo::implementation_slot(), tag]),
            )
            .await?;
            if word != implementation.into_word() {
                // Решение 628: владельцу — сразу и один раз на смену.
                super::impl_change::told(ctx, &p.id, proxy, Address::from_word(word), implementation);
                return Err(wrong(format!(
                    "прокси {proxy:#x}: реализация EIP-1967 {:#x}, ожидалась {implementation:#x} — владелец сменил \
                     реализацию, сверить исходник и обновить dex.pool_implementation / dex.pmm_runtime_hashes",
                    Address::from_word(word)
                )));
            }
            super::impl_change::settled(ctx, proxy);
            Ok(())
        });
    tokio::try_join!(try_join_all(codes), try_join_all(slots))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redeployed_router_and_changed_hash_or_swapped_roles() {
        for addresses in [[3, 4], [7, 9]] {
            let [oracle, vault] = addresses.map(Address::with_last_byte);
            let mut code = vec![0x7f];
            code.extend_from_slice(oracle.into_word().as_slice());
            code.push(0x7f);
            code.extend_from_slice(vault.into_word().as_slice());
            let hash = keccak256(&code);
            assert!(code_matches(&code, hash, &[(1, oracle), (34, vault)]));
            assert!(!code_matches(
                &code,
                B256::ZERO,
                &[(1, oracle), (34, vault)]
            ));
            assert!(!code_matches(&code, hash, &[(1, vault), (34, oracle)]));
            assert!(!code_matches(&code, hash, &[(usize::MAX, oracle)]));
            assert!(!code_matches(&[], keccak256([]), &[]));
        }
    }
    /// Решение 511: записанный код роутера ElfomoFi в BSC (4647 байт) — хеш и PUSH32 оракула / хранилища по смещениям
    /// профиля elfomofi-bsc (config/pmm_bsc.json); смещения Base на этом коде не проходят.
    #[test]
    fn bsc_router_code_matches_profile_offsets() {
        let cfg: serde_json::Value = serde_json::from_str(include_str!("../../../../config/pmm_bsc.json")).unwrap();
        let p = &cfg["profiles"]["elfomofi-bsc"];
        let code = alloy_primitives::hex::decode(
            include_str!("../../../../tests/data/bsc_pmm_2026-12-07/elfomofi_router_bsc.hex").trim().trim_start_matches("0x"),
        )
        .unwrap();
        let at = |k: &str, role: &str| -> Vec<(usize, Address)> {
            let role: Address = p[role].as_str().unwrap().parse().unwrap();
            p[k].as_array().unwrap().iter().map(|v| (v.as_str().unwrap().parse().unwrap(), role)).collect()
        };
        let mut immutables = at("dex.pmm_pricing_offsets", "dex.oracle");
        immutables.extend(at("dex.pmm_vault_offsets", "dex.vault"));
        let hash: B256 = p["dex.pmm_runtime_hashes"][0].as_str().unwrap().parse().unwrap();
        assert!(code_matches(&code, hash, &immutables));
        let oracle: Address = p["dex.oracle"].as_str().unwrap().parse().unwrap();
        assert!(!code_matches(&code, hash, &[(401, oracle)]));
    }
}
