//! Файл: venues/bsc_dex/pools/module_pin.rs.
//! Что делает: правило списка dex.module_runtime_hashes для подписанного поручения прямого модуля
//! (TASKS, аудит settle-pools-fix4 вопрос 1, вариант «б»).
//! В поручение идёт только хеш, проверенный по коду модуля на блоке (direct_module::verified_hash).
//! Проба без блока кода не читает: ей допустим только список из одного хеша.
//! Кто вызывает: exec (Fluid DEX Lite, LLAMMA, Mooniswap, Motoswap), quote без блока.
use super::super::ctx::Ctx;
use super::direct_module;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy_primitives::B256;

/// Единственный хеш списка. Принимает: проверенный список. Возвращает: хеш, если он ровно один.
pub fn single(hashes: &[B256]) -> Option<B256> {
    match hashes {
        [one] => Some(*one),
        _ => None,
    }
}

/// Хеш для поручения без проверки кода на блоке. Принимает: окружение, id DEX.
/// Возвращает: хеш при списке из одного; иначе NoRoute с числом хешей.
pub fn sole(ctx: &Ctx, id: &str) -> GatewayResult<B256> {
    let hashes = direct_module::configured(ctx, id)?;
    single(&hashes).ok_or_else(|| {
        ctx.err(
            ErrorCode::NoRoute,
            format!(
                "dex.module_runtime_hashes [dex:{id}]: без проверки кода на блоке допустим ровно 1 хеш, задано {}",
                hashes.len()
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::single;
    use alloy_primitives::B256;
    use serde_json::Value;

    /// Списки из config/first_run_dex.json: LLAMMA (один хеш) и Fluid DEX Lite Ethereum (три сборки).
    fn hashes(id: &str) -> Vec<B256> {
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/config/first_run_dex.json")).unwrap();
        let all: Value = serde_json::from_str(&raw).unwrap();
        let mut found = None;
        let mut stack = vec![&all];
        while let Some(v) = stack.pop() {
            if v.get("id").and_then(Value::as_str) == Some(id)
                && let Some(list) = v.pointer("/settings/dex.module_runtime_hashes").and_then(Value::as_array)
            {
                found = Some(list.iter().map(|h| h.as_str().unwrap().parse().unwrap()).collect());
            }
            match v {
                Value::Array(a) => stack.extend(a),
                Value::Object(o) => stack.extend(o.values()),
                _ => {}
            }
        }
        found.unwrap_or_else(|| panic!("{id}: нет dex.module_runtime_hashes"))
    }

    #[test]
    fn one_hash_probes_list_needs_block() {
        let llamma = hashes("curve-llamalend-ethereum");
        assert_eq!(single(&llamma), Some(llamma[0]));
        let fluid = hashes("fluid-dex-lite-ethereum");
        assert_eq!(fluid.len(), 3);
        assert_eq!(single(&fluid), None);
        assert_eq!(single(&[]), None);
    }
}
