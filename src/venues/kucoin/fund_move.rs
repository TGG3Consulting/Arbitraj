//! Файл: venues/kucoin/fund_move.rs
//! Что делает: перевод между своими счетами KuCoin — основным (main, funding) и торговым (trade): после зачисления
//! депозита на main — на trade (решение 102, deposit_to_trading), перед выводом — с trade на main (вывод идёт только с
//! main). Деньги внутри KuCoin, без комиссии; без ответа — «итог неизвестен», без повторов.
//! Кто вызывает: mod.rs (deposit_to_trading), transfers.rs (перед выводом).
//! От чего зависит: rest.rs, num.rs, ctx.rs, deposit_addr.rs, getrandom.
//! Настройки: venue.deposit_to_spot [kucoin] (да — переводить зачисленное с main на trade), venue.withdraw_from_trade
//! [kucoin] (да — перед выводом переводить сумму с trade на main), venue.bsc_network / venue.arbitrum_network (адрес депозита —
//! на какой счёт; сеть — по Asset.chain монеты, решение 431).
//!
//! Официально:
//! - Flex Transfer POST /api/v3/accounts/universal-transfer (право FlexTransfers, пул Management, вес 4)
//!   https://www.kucoin.com/docs-new/api-3470147 — clientOid* («e.g. UUID, with a maximum length of 128 bits»),
//!   currency*, amount* («a positive integer multiple of the currency precision»), type* INTERNAL («Transfer within
//!   account»), fromAccountType* / toAccountType* (MAIN, TRADE, …); ответ data.orderId. Прежний Internal Transfer
//!   POST /api/v2/accounts/inner-transfer помечен в спецификации «abandon» — не используется.
//! - Вывод только с main: код 115007 «withdrawals only come from the funds account, so transfer funds there first»
//!   (https://www.kucoin.com/docs-new/error-code/spot); депозит по умолчанию — на MAIN («the default is MAIN»,
//!   Add Deposit Address V3).

use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::Asset;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::ctx::Ctx;
use super::deposit_addr::DepositAddrs;
use super::errors::Op;
use super::reply::Pool;
use super::{num, rest};

/// Счета — значения fromAccountType / toAccountType из документации.
pub const MAIN: &str = "MAIN";
pub const TRADE: &str = "TRADE";

/// Что делает: зачисленный депозит — с main на trade, если включено venue.deposit_to_spot и адрес депозита сети монеты
/// (решение 431: сеть по Asset.chain) зачисляет на MAIN. Принимает: монету, сумму. Возвращает: None — переводить не нужно; Some(текст) — переведено.
/// Ошибки: адрес депозита, сумма, коды KuCoin, OutcomeUnknown.
pub async fn to_trade(
    ctx: &Ctx,
    addrs: &DepositAddrs,
    asset: &Asset,
    amount: Decimal,
) -> GatewayResult<Option<String>> {
    if !ctx.flag("venue.deposit_to_spot").unwrap_or(false) {
        return Ok(None);
    }
    // Решение 431: сеть — по монете запроса (Asset.chain: без сети — venue.bsc_network, как раньше; другая сеть —
    // её имя у биржи, gateway/own_nets.rs), а не зашитая сеть BSC.
    let chain = crate::gateway::own_nets::name_of(&ctx.settings, ctx.at(), asset.chain.as_ref())
        .map_err(|e| ctx.tag(e))?;
    if addrs.get(ctx, asset, &chain).await?.to == TRADE {
        return Ok(None);
    }
    move_funds(ctx, &asset.ticker, amount, MAIN, TRADE)
        .await
        .map(Some)
}

/// Что делает: перед выводом — с trade на main столько, сколько на main не хватает до суммы вывода, если включено
/// venue.withdraw_from_trade. Решение 166: повтор вывода после 115008 (core/transfer_locked.rs) — сумма уже на main с
/// прошлой попытки, второй перевод не нужен (иначе — отказ «не хватает» на trade).
/// Принимает: тикер, сумму. Возвращает: None — выключено или на main уже хватает; Some(текст) — переведено.
/// Ошибки: баланс main, как move_funds.
pub async fn to_main(
    ctx: &Ctx,
    ticker: &str,
    amount: Decimal,
) -> GatewayResult<Option<(Decimal, String, Option<String>)>> {
    if !ctx.flag("venue.withdraw_from_trade").unwrap_or(false) {
        return Ok(None);
    }
    let need = amount - main_available(ctx, ticker).await?;
    if need <= Decimal::ZERO {
        return Ok(None);
    }
    move_funds_with_receipt(ctx, ticker, need, TRADE, MAIN)
        .await
        .map(|(message, order_id)| Some((need, message, order_id)))
}

/// Доступно на main по монете — Get Account List - Spot GET /api/v1/accounts?currency=&type=main
/// (https://www.kucoin.com/docs-new/api-3470125, поле available). Нет записи — 0. Ошибки: ключи, связь, ответ KuCoin.
pub(super) async fn main_available(ctx: &Ctx, ticker: &str) -> GatewayResult<Decimal> {
    let q = vec![
        ("currency", ticker.to_string()),
        ("type", MAIN.to_lowercase()),
    ];
    let data = rest::signed(
        ctx,
        Method::GET,
        "/api/v1/accounts",
        q,
        None,
        Op::Other,
        Pool::Management,
    )
    .await?;
    let mut sum = Decimal::ZERO;
    for b in data.as_array().into_iter().flatten() {
        if num::text_opt(b, "currency").as_deref() == Some(ticker) {
            sum += num::dec(b, "available")?;
        }
    }
    Ok(sum)
}

/// Что делает: один перевод INTERNAL между счетами.
/// Принимает: тикер, сумму, счёт-источник, счёт-получатель. Возвращает: текст для журнала (с orderId KuCoin).
/// Ошибки: сумма не больше нуля, ключи, коды KuCoin, OutcomeUnknown (без ответа — не повторяется).
pub async fn move_funds(
    ctx: &Ctx,
    ticker: &str,
    amount: Decimal,
    from: &str,
    to: &str,
) -> GatewayResult<String> {
    move_funds_with_receipt(ctx, ticker, amount, from, to)
        .await
        .map(|(message, _)| message)
}

async fn move_funds_with_receipt(
    ctx: &Ctx,
    ticker: &str,
    amount: Decimal,
    from: &str,
    to: &str,
) -> GatewayResult<(String, Option<String>)> {
    if amount <= Decimal::ZERO {
        return Err(ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!("Перевод {from} → {to} не отправлен: сумма {amount} {ticker} не больше нуля"),
        )));
    }
    let body = json!({
        "clientOid": client_oid()?,
        "currency": ticker,
        "amount": amount.normalize().to_string(),
        "type": "INTERNAL",
        "fromAccountType": from,
        "toAccountType": to,
    });
    let path = "/api/v3/accounts/universal-transfer";
    let data = rest::signed(
        ctx,
        Method::POST,
        path,
        vec![],
        Some(body),
        Op::Move,
        Pool::Management,
    )
    .await?;
    let id = num::text_opt(&data, "orderId").filter(|v| !v.is_empty());
    let display_id = id.as_deref().unwrap_or("—");
    let message = format!(
        "KuCoin: {} {ticker} переведено {from} → {to} (orderId {display_id})",
        amount.normalize()
    );
    Ok((message, id))
}

/// clientOid — 128 случайных бит в hex (32 знака): «e.g. UUID, with a maximum length of 128 bits». Ошибка Internal —
/// нет системного источника случайных чисел.
fn client_oid() -> GatewayResult<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| {
        GatewayError::new(
            ErrorCode::Internal,
            None,
            format!("генератор случайных чисел: {e}"),
        )
    })?;
    Ok(hex::encode(b))
}
