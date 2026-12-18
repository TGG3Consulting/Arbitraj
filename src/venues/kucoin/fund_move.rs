//! Файл: venues/kucoin/fund_move.rs
//! Что делает: перевод между своими счетами KuCoin — основным (main, funding) и торговым (trade): после зачисления
//! депозита на main — на trade (решение 102, deposit_to_trading), перед выводом — с trade на main (вывод идёт только с
//! main). Деньги внутри KuCoin, без комиссии; без ответа — «итог неизвестен», без повторов.
//! Решение 518: каждый перевод — через книгу денег сделки (gateway/fund_book_run.rs), «всё или ничего».
//! Кто вызывает: mod.rs (deposit_to_trading, move_to_trading), transfers.rs (перед выводом).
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
use crate::gateway::fund_book::{self, Dest};
use crate::gateway::fund_book_run::{Move, not_applicable, run_move, search_of};
use crate::gateway::fund_book_scope;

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

/// Что делает: перед выводом — с trade на main столько, сколько не хватает ДЕНЕГ ЭТОЙ СДЕЛКИ на main до суммы вывода,
/// если включено venue.withdraw_from_trade. Решение 518 (вместо решения 166 «− main_available»): свои деньги на main —
/// по книге (gateway/fund_book.rs: шаг OnWithdrawAcc ключа сделки), чужие (пыль, другие сделки, ручные) не
/// засчитываются; повтор после 115008 (core/transfer_locked.rs, «Перегнать») видит OnWithdrawAcc и не переводит.
/// Принимает: тикер, сумму. Возвращает: None — выключено или свои уже на main; Some((сумма, текст, orderId)) —
/// переведено. Ошибки: книга недоступна (OutcomeUnknown), как move_funds.
pub async fn to_main(
    ctx: &Ctx,
    ticker: &str,
    amount: Decimal,
) -> GatewayResult<Option<(Decimal, String, Option<String>)>> {
    if !ctx.flag("venue.withdraw_from_trade").unwrap_or(false) {
        return Ok(None);
    }
    let key = fund_book_scope::key(&ctx.venue().0, ticker);
    let own = fund_book::owned(&key)
        .map_err(|e| ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, e)))?;
    let need = amount - own;
    if need <= Decimal::ZERO {
        return Ok(None);
    }
    move_funds_with_receipt(ctx, ticker, need, TRADE, MAIN)
        .await
        .map(|(message, order_id)| Some((need, message, order_id)))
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

/// Что делает: перевод через книгу денег сделки (решение 518, gateway/fund_book_run.rs): до POST — шаг Moving, успех —
/// вся сумма (на main — OnWithdrawAcc, на trade — OnTradingAcc), отказ — шаг снят, без ответа — Unknown и тревога.
/// Поиска в истории нет: Account Ledgers (https://www.kucoin.com/docs-new/rest/account-info/account-funding/get-account-ledgers-spot-margin)
/// не описывает значения полей записи перевода и не отдаёт наш clientOid — до записанного ответа API (docs/TASKS.md).
/// Принимает: тикер, сумму, счета. Возвращает: (текст, orderId). Ошибки: как post_move, запись книги занята.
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
    let oid = client_oid()?;
    let mv = Move {
        venue: ctx.venue().0,
        ticker: ticker.into(),
        from: from.into(),
        to: to.into(),
        amount,
        dest: if to == MAIN { Dest::WithdrawAcc } else { Dest::TradingAcc },
        client_id: oid.clone(),
    };
    let search = search_of(&ctx.settings, ctx.at());
    let sent = post_move(ctx, ticker, amount, (from, to), oid);
    run_move(mv, sent, not_applicable, search).await.map_err(|e| ctx.tag(e))
}

/// Что делает: один POST Flex Transfer INTERNAL (https://www.kucoin.com/docs-new/api-3470147).
/// Принимает: тикер, сумму, счета, clientOid. Возвращает: (текст для журнала, orderId). Ошибки: ключи, коды KuCoin,
/// OutcomeUnknown (без ответа — не повторяется).
async fn post_move(
    ctx: &Ctx,
    ticker: &str,
    amount: Decimal,
    (from, to): (&str, &str),
    oid: String,
) -> GatewayResult<(String, Option<String>)> {
    let body = json!({
        "clientOid": oid,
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
