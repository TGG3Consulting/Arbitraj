//! Swaap Maker V2: подписанная котировка (docs.swaap.xyz «Getting started», раздел RFQ API → /v1/rfq/quote).
//! Запрос: origin / sender / recipient — кошелёк сделки (он сам вызывает router), timestamp — секунды, order_type
//! 1 = SELL (amount — вход) / 2 = BUY (amount — выход), token_in / token_out, amount — целое строкой, tolerance,
//! network_id — сеть площадки (профиль evm_profiles, И6), referral_fees = 0. Ответ: router, calldata, expiration
//! (секунды), expected_price, guaranteed_price («will be met or revert»), amount, id. Исполнение — `router.call(calldata)` (раздел Settlement).
//! Кто вызывает: rfq_api/firm.rs. От чего зависит: rfq_api/client.rs.
//! Настройки: swaap.tolerance (допуск цены запроса; docs: «should be > 0 or will be mapped to 0.01618034»).
use super::{Kind, client, fail, firm::Offer, worst::Quoted};
use crate::{gateway::errors::GatewayResult, venues::bsc_dex::ctx::Ctx};
use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// Что делает: запрос подписанной котировки. Принимает: кошелёк, сеть, вход, выход, сумму, точный ли выход.
/// Возвращает: контракт, calldata, срок, цены. Ошибки: допуск не задан / ≤ 0, ответ без полей, success = false.
pub(super) async fn offer(
    ctx: &Ctx,
    who: Address,
    chain: u64,
    (input, output): (Address, Address),
    qty: U256,
    by_target: bool,
) -> GatewayResult<Offer> {
    let tolerance = ctx.dec("swaap.tolerance")?;
    if tolerance <= Decimal::ZERO || tolerance >= Decimal::ONE {
        return Err(fail(ctx, "Swaap: swaap.tolerance должна быть больше 0 и меньше 1"));
    }
    let tol: Value = serde_json::from_str(&tolerance.normalize().to_string())
        .map_err(|_| fail(ctx, "Swaap: swaap.tolerance не число"))?;
    let body = json!({
        "origin": who, "sender": who, "recipient": who,
        "timestamp": chrono::Utc::now().timestamp().max(0),
        "order_type": if by_target { 2 } else { 1 },
        "token_in": input, "token_out": output, "amount": qty.to_string(),
        "tolerance": tol, "network_id": chain, "referral_fees": 0,
    });
    let raw = client::call(ctx, Kind::Swaap, "/v1/rfq/quote", Some(&body))
        .await?
        .ok_or_else(|| fail(ctx, "Swaap: пустой ответ котировки"))?;
    parse(ctx, &raw, who, tolerance)
}

/// Что делает: разбор ответа /v1/rfq/quote. Принимает: JSON, кошелёк (recipient ответа должен быть им), допуск.
/// Возвращает: Offer. Ошибки: нет router / calldata / expiration, recipient чужой, нет expected_price или
/// guaranteed_price (без неё порог сделки не с чем сверить).
pub(super) fn parse(ctx: &Ctx, raw: &Value, who: Address, tolerance: Decimal) -> GatewayResult<Offer> {
    let bad = || fail(ctx, "Swaap: в ответе нет router, calldata, expiration или recipient не наш кошелёк");
    let to: Address = raw["router"].as_str().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
    let data: Bytes = raw["calldata"].as_str().and_then(|s| s.parse().ok()).filter(|b: &Bytes| b.len() >= 4).ok_or_else(bad)?;
    let expiry = raw["expiration"].as_u64().ok_or_else(bad)?;
    let recipient: Option<Address> = raw["recipient"].as_str().and_then(|s| s.parse().ok());
    if recipient.is_some_and(|r| r != who) || to.is_zero() {
        return Err(bad());
    }
    let price = |k: &str| {
        let text = raw[k].as_str().map_or_else(|| raw[k].to_string(), str::to_owned);
        text.parse().or_else(|_| Decimal::from_scientific(&text)).ok().filter(|v: &Decimal| *v > Decimal::ZERO)
    };
    let (Some(expected), Some(guaranteed)) = (price("expected_price"), price("guaranteed_price")) else {
        return Err(fail(ctx, "Swaap: в ответе нет expected_price или guaranteed_price — порог сделки не с чем сверить"));
    };
    Ok(Offer { to, data, expiry, quoted: Some((Quoted { expected, guaranteed }, tolerance)) })
}
