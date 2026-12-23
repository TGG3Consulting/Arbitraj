//! Renegade: внешнее совпадение (Solver RFQ) — котировка и сборка calldata на auth-сервере сети
//! (docs.renegade.fi «Solver RFQ», «Contract addresses and API endpoints v2», «Rate Limits»: срок котировки 10 с;
//! формат — rust-sdk renegade-fi b39982db: api_types/mod.rs маршруты, request_response.rs, order_types.rs,
//! malleable_match.rs).
//! 1) POST /v2/external-matches/get-quote?disable_gas_sponsorship=true&refund_native_eth=false, тело
//!    {external_order: {input_mint, output_mint, input_amount, output_amount, use_exact_output_amount, min_fill_size}}
//!    (суммы — целые строкой); 204 — котировки нет. Спонсорство газа выключено: возврат газа меняет выплату после
//!    котировки и ограничен суточным лимитом ключа (Rate Limits — Gas Sponsorship).
//! 2) POST /v2/external-matches/assemble-match-bundle, тело {do_gas_estimation: false, receiver_address: null,
//!    order: {type: "quoted-order", signed_quote, updated_order: null}} → match_bundle {match_result
//!    {min_input_amount, max_input_amount}, settlement_tx {to, input|data, value}, deadline (мс эпохи)}.
//!
//! Точный вход: сумма входа — первый аргумент calldata (байты 4..36, malleable_match.rs set_input_amount_calldata),
//! ставится ровно qty в пределах [min, max]. Нативный ETH (0xEeee…, value ≠ 0) не берётся — только ERC20.
//! Кто вызывает: rfq_api/firm.rs. От чего зависит: rfq_api/client.rs.
//! Настройки: нет своих (адрес и ключи — client.rs).
use super::{Kind, client, fail, firm::Offer};
use crate::{gateway::errors::GatewayResult, venues::bsc_dex::ctx::Ctx};
use alloy_primitives::{Address, Bytes, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const QUOTE: &str = "/v2/external-matches/get-quote?disable_gas_sponsorship=true&refund_native_eth=false";
const ASSEMBLE: &str = "/v2/external-matches/assemble-match-bundle";

/// Что делает: котировка и сборка. Принимает: вход, выход, сумму, точный ли выход. Возвращает: Offer.
/// Ошибки: нет котировки (204), ответ без полей, нативный ETH, сумма вне пределов совпадения.
pub(super) async fn offer(ctx: &Ctx, (input, output): (Address, Address), qty: U256, by_target: bool) -> GatewayResult<Offer> {
    let none = || fail(ctx, "Renegade: котировки на этот объём нет");
    let (i, o) = if by_target { ("0".to_string(), qty.to_string()) } else { (qty.to_string(), "0".to_string()) };
    let order = json!({"input_mint": input, "output_mint": output, "input_amount": i, "output_amount": o,
        "use_exact_output_amount": by_target, "min_fill_size": "0"});
    let quote = client::call(ctx, Kind::Renegade, QUOTE, Some(&json!({"external_order": order})))
        .await?
        .ok_or_else(none)?;
    let signed = quote.get("signed_quote").cloned().ok_or_else(none)?;
    let body = json!({"do_gas_estimation": false, "receiver_address": null,
        "order": {"type": "quoted-order", "signed_quote": signed, "updated_order": null}});
    let bundle = client::call(ctx, Kind::Renegade, ASSEMBLE, Some(&body)).await?.ok_or_else(none)?;
    parse(ctx, &bundle, (input, output), (!by_target).then_some(qty))
}

/// Что делает: разбор ответа сборки. Принимает: JSON, пару, точный вход (None — точный выход).
/// Возвращает: Offer (to, calldata с суммой входа, срок в секундах). Ошибки: см. offer.
pub(super) fn parse(ctx: &Ctx, raw: &Value, pair: (Address, Address), exact_in: Option<U256>) -> GatewayResult<Offer> {
    let bad = || fail(ctx, "Renegade: в ответе сборки нет settlement_tx, пределов суммы или срока");
    let b = &raw["match_bundle"];
    let tx = &b["settlement_tx"];
    let to: Address = tx["to"].as_str().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
    let mut data: Vec<u8> = tx.get("input").or_else(|| tx.get("data")).and_then(Value::as_str)
        .and_then(|s| s.parse::<Bytes>().ok()).filter(|d| d.len() >= 36).ok_or_else(bad)?.to_vec();
    let value = tx["value"].as_str().map_or(Some(U256::ZERO), |s| s.parse::<U256>().ok()).ok_or_else(bad)?;
    let m = &b["match_result"];
    let mint = |k: &str| m[k].as_str().and_then(|s| s.parse::<Address>().ok());
    let amount = |k: &str| m[k].as_str().and_then(|s| s.parse::<U256>().ok());
    let (lo, hi) = (amount("min_input_amount").ok_or_else(bad)?, amount("max_input_amount").ok_or_else(bad)?);
    if !value.is_zero() || (mint("input_mint"), mint("output_mint")) != (Some(pair.0), Some(pair.1)) {
        return Err(fail(ctx, "Renegade: совпадение не на эту пару ERC20 или с нативным ETH"));
    }
    if let Some(q) = exact_in {
        if q < lo || q > hi {
            return Err(fail(ctx, "Renegade: точный вход вне пределов совпадения"));
        }
        data[4..36].copy_from_slice(&q.to_be_bytes::<32>());
    }
    // deadline — миллисекунды эпохи (order_types.rs: «in milliseconds since the epoch»).
    let expiry = b["deadline"].as_u64().ok_or_else(bad)? / 1000;
    Ok(Offer { to, data: data.into(), expiry, tolerance: Decimal::ZERO })
}
