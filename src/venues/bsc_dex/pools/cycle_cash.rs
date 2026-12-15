//! Проверка расчётного ERC20 цикла на финализированном блоке: код (keccak256 runtime профиля), символ — валюта учёта
//! (решение 530: валюта сети площадки, settings/net_currency.rs), знаки — из профиля, если заданы; связка моста (l1Token, l2Bridge) — только
//! в режиме моста (профиль с исходным токеном и мостом, settings/cycle_cash.rs). Аудит f9c83908, п. 10: раньше символ
//! «USDT», знаки 6 и связка моста были зашиты и сверялись всегда.
//! Кто вызывает: quote/cycle_cash.rs (checked). От чего зависит: settings/cycle_cash.rs, nami.rs, nami_batch.rs.
//! Настройки: dex_dex.bridged_usdt [площадка] (профиль), dex.evm_chain_id.
use super::super::ctx::Ctx;
use super::{nami, nami_batch as batch};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    settings::{cycle_cash::Profile, net_currency::KEY},
};
use alloy_primitives::keccak256;
use serde_json::json;

alloy::sol! {interface IBridgedCash {
    function l1Token() external view returns(address);
    function l2Bridge() external view returns(address);
    function decimals() external view returns(uint8);
    function symbol() external view returns(string);
}}
/// Что делает: проверка профиля расчётного токена (см. шапку). Принимает: окружение, профиль. Возвращает: знаки токена
/// (decimals() на финализированном блоке). Ошибки: NoRoute — сеть, код, символ, знаки или связка моста не совпали;
/// узел, BadResponse.
pub(in crate::venues::bsc_dex) async fn verify(ctx: &Ctx, p: Profile) -> GatewayResult<u8> {
    let fail = || {
        ctx.err(
            ErrorCode::NoRoute,
            "Не подтверждена исходная сеть, реализация или валюта расчётного USDT",
        )
    };
    if ctx.chain_id() != Some(p.chain) {
        return Err(fail());
    }
    let tag = nami::block(ctx, "finalized").await?;
    let [code, d, s] = batch::read(
        ctx,
        [
            ("eth_getCode", json!([p.token, tag])),
            batch::view(&tag, p.token, IBridgedCash::decimalsCall {}),
            batch::view(&tag, p.token, IBridgedCash::symbolCall {}),
        ],
    )
    .await?;
    let decimals = batch::decode(&d, IBridgedCash::decimalsCall {})?;
    // Связка моста — только в режиме моста (у своего токена l1Token / l2Bridge нет — вызов откатился бы).
    let link = if p.bridged() {
        let [r, b] = batch::read(
            ctx,
            [
                batch::view(&tag, p.token, IBridgedCash::l1TokenCall {}),
                batch::view(&tag, p.token, IBridgedCash::l2BridgeCall {}),
            ],
        )
        .await?;
        batch::decode(&r, IBridgedCash::l1TokenCall {})? == p.remote
            && batch::decode(&b, IBridgedCash::l2BridgeCall {})? == p.bridge
    } else {
        true
    };
    if code.is_empty()
        || keccak256(&code) != p.runtime
        || !link
        || p.decimals.is_some_and(|want| want != decimals)
        || ctx.text(KEY).ok() != Some(batch::decode(&s, IBridgedCash::symbolCall {})?)
    {
        return Err(fail());
    }
    Ok(decimals)
}
