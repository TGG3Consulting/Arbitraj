//! «Проверить подключение» ключа Swaap / Renegade (кнопка у секрета, POST /api/venues/{id}/sources/{source}/check-key).
//! Swaap: GET /v1/rfq/tokens?network_id=<сеть площадки> с x-api-key (docs.swaap.xyz «/v1/rfq/tokens»).
//! Renegade: GET /v2/metadata/exchange с подписью (rust-sdk api_types/exchange_metadata.rs): chain_id = сеть площадки,
//! settlement_contract_address — есть ли в renegade.roles (пишется в ответ). Подписей кошелька и сделок нет.
//! Кто вызывает: venue.rs check_source_key. От чего зависит: rfq_api/client.rs, rfq_api/roles.rs.
//! Настройки: swaap.base_url, renegade.auth_url, renegade.roles; секреты — client.rs.
use super::{Kind, client, fail, roles};
use crate::{
    gateway::{contract::ConnectionCheck, errors::GatewayResult},
    venues::bsc_dex::ctx::Ctx,
};
use alloy_primitives::Address;
use serde_json::Value;

/// Что делает: проверяет ключ чтением. Принимает: контекст площадки, источник. Возвращает: «подключено» с подробностями.
/// Ошибки: нет сети, адрес не официальный, секрет не введён, HTTP не 2xx, ответ другой сети.
pub(in crate::venues::bsc_dex) async fn check_key(ctx: &Ctx, k: Kind) -> GatewayResult<ConnectionCheck> {
    let chain = ctx.chain_id().ok_or_else(|| fail(ctx, format!("{}: у площадки нет сети (dex.evm_chain_id)", k.label())))?;
    match k {
        Kind::Swaap => {
            let raw = client::call(ctx, k, &format!("/v1/rfq/tokens?network_id={chain}"), None).await?;
            let n = raw.as_ref().and_then(|v| v["tokens"].as_object()).map_or(0, |m| m.len());
            Ok(ConnectionCheck { ok: true, details: format!("Swaap принял ключ: токенов сети {chain} — {n}") })
        }
        Kind::Renegade => {
            let raw = client::call(ctx, k, "/v2/metadata/exchange", None).await?.unwrap_or(Value::Null);
            if raw["chain_id"].as_u64() != Some(chain) {
                return Err(fail(ctx, format!("Renegade: auth-сервер другой сети (ожидалась {chain})")));
            }
            let settle: Option<Address> = raw["settlement_contract_address"].as_str().and_then(|s| s.parse().ok());
            let known = settle.is_some_and(|a| roles::find(ctx, k, a).is_ok());
            Ok(ConnectionCheck {
                ok: true,
                details: format!(
                    "Renegade принял ключ; контракт расчёта {} — {}",
                    settle.map_or("нет".into(), |a| a.to_string()),
                    if known { "есть в renegade.roles" } else { "нет в renegade.roles" }
                ),
            })
        }
    }
}
