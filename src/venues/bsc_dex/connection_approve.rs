//! Файл: venues/bsc_dex/connection_approve.rs
//! Что делает: часть «Сброс разрешения» в «Проверить подключение» площадки DEX сети Ethereum mainnet (dex.evm_chain_id
//! = 1, eth_dex). Контракт USDT Ethereum (TetherToken) не даёт сменить ненулевое разрешение на другое ненулевое —
//! нужен approve(0) перед новым (docs/SETTINGS_CASES.md, dex.approve_reset_tokens: на блоке 26494988 замена
//! 238687899 → 238687900 вернула revert). Сброс до нуля делается только для токенов из dex.approve_reset_tokens
//! (wallet/approve.rs erc20_changes). При разрешении на сумму сделки (dex.approve_unlimited = нет) остаток
//! разрешения после сделки бывает ненулевым — без сброса следующее разрешение расчётной монеты откатится. Поэтому
//! расчётная монета (dex.settlement_contract) должна быть в списке; иначе — понятная причина. При
//! dex.approve_unlimited = да разрешение одно, на максимум, и не меняется — сброс не нужен.
//! Другие сети — часть не нужна (описание без ошибки).
//! Кто вызывает: connection.rs (check).
//! От чего зависит: ctx.rs, settings/evm_profiles.rs (ETHEREUM_MAINNET, settlement_contract).
//! Настройки: dex.evm_chain_id, dex.approve_unlimited, dex.settlement_contract, dex.approve_reset_tokens [площадка DEX].

use crate::gateway::errors::ErrorCode;
use crate::settings::evm_profiles::{ETHEREUM_MAINNET, settlement_contract};

use super::ctx::Ctx;

/// Что делает: проверяет, что при разрешении на сумму сделки расчётная монета Ethereum сбрасывается до нуля.
/// Принимает: окружение. Возвращает: описание или текст причины (настройка не задана, монеты нет в списке).
/// Ошибок нет (всё — в тексте).
pub fn check(ctx: &Ctx) -> Result<String, String> {
    if ctx.chain_id() != Some(ETHEREUM_MAINNET) {
        return Ok("не нужен: сеть не Ethereum mainnet".into());
    }
    let unlimited = ctx.flag("dex.approve_unlimited").map_err(|e| e.message)?;
    if unlimited {
        return Ok("не нужен: dex.approve_unlimited = да (одно разрешение на максимум)".into());
    }
    let cash = settlement_contract(&ctx.settings, ctx.place.id, "", "")?.ok_or(
        "не задана dex.settlement_contract — расчётная монета неизвестна, сброс разрешения не проверить",
    )?;
    let list = match ctx.settings.addresses("dex.approve_reset_tokens", ctx.at()) {
        Ok(v) => v,
        Err(e) if e.code == ErrorCode::NotConfigured => Vec::new(),
        Err(e) => return Err(e.message),
    };
    if list.contains(&cash) {
        Ok(format!(
            "расчётная монета {cash:#x} в dex.approve_reset_tokens — перед новым разрешением approve(0)"
        ))
    } else {
        Err(format!(
            "расчётной монеты {cash:#x} нет в dex.approve_reset_tokens при dex.approve_unlimited = нет: \
             у USDT Ethereum смена ненулевого разрешения на другое откатывается — добавьте её в список \
             (или dex.approve_unlimited = да)"
        ))
    }
}
