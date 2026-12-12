//! Файл: venues/bitget/fund_move.rs
//! Что делает: перевод между своими счетами Bitget — спот (spot) и фонд (p2p, «P2P/funding account»): после зачисления
//! депозита — с фонда на спот (решение 102, deposit_to_trading), перед выводом — со спота на фонд. Оба — только если
//! включены настройкой: на какой счёт Bitget зачисляет депозит и с какого выводит, в документации Classic не сказано
//! (вопрос Тиграну; проверить первым депозитом и малым выводом). Деньги внутри Bitget; без ответа — «итог неизвестен»,
//! без повторов.
//! Отказ вывода после перевода spot → p2p (аудит круга Base 29.11.2026): сумма возвращается p2p → spot по факту отказа
//! (undo_funding) — иначе деньги оставались на фонде, а ядро считало их на споте.
//! Кто вызывает: mod.rs (deposit_to_trading), transfers.rs (перед выводом и после его отказа).
//! От чего зависит: rest.rs, num.rs, ctx.rs, getrandom.
//! Настройки: venue.deposit_to_spot [bitget] (да — зачисленное переводить p2p → spot), venue.withdraw_from_trade
//! [bitget] (да — перед выводом переводить сумму spot → p2p).
//!
//! Официально — Transfer POST /api/v2/spot/wallet/transfer («10 times/1s (UID)»)
//! https://www.bitget.com/docs/catalog/classic-spot-account/classic-spot-account#transfer — fromType*, toType* («spot:
//! Spot account», «p2p: P2P/funding account», …), amount*, coin*, clientOid («If you set duplicate clientOid, it will
//! return the result of existing clientOid transfer»); ответ data {transferId, clientOid}. Право ключа — «Transfer»
//! (код wtow в authorities, account.rs). Зачисление депозита сразу на спот можно включить и без перевода: Modify Deposit
//! Account POST /api/v2/spot/wallet/modify-deposit-account (coin, accountType spot / funding / …) — в кабинете или API.

use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::Asset;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use crate::gateway::fund_book::Dest;

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Счета — значения fromType / toType из документации.
pub const SPOT: &str = "spot";
pub const FUNDING: &str = "p2p";

/// Что делает: зачисленный депозит — с фонда на спот, если включено venue.deposit_to_spot.
/// Принимает: монету, сумму. Возвращает: None — выключено; Some(текст) — переведено. Ошибки: как move_funds.
pub async fn to_spot(ctx: &Ctx, asset: &Asset, amount: Decimal) -> GatewayResult<Option<String>> {
    if !ctx.flag("venue.deposit_to_spot").unwrap_or(false) {
        return Ok(None);
    }
    move_funds(ctx, &asset.ticker, amount, FUNDING, SPOT)
        .await
        .map(Some)
}

/// Что делает: перед выводом — сумму со спота на фонд, если включено venue.withdraw_from_trade.
/// Принимает: тикер, сумму. Возвращает: None — выключено; Some(текст) — переведено. Ошибки: как move_funds.
pub async fn to_funding(ctx: &Ctx, ticker: &str, amount: Decimal) -> GatewayResult<Option<String>> {
    if !ctx.flag("venue.withdraw_from_trade").unwrap_or(false) {
        return Ok(None);
    }
    // Решение 518: своё этой сделки на p2p — по книге; повтор вывода второй раз не переводит.
    let key = crate::gateway::fund_book_scope::key(&ctx.venue().0, ticker);
    let amount = amount - crate::gateway::fund_book_withdraw::own(&key).map_err(|e| ctx.tag(e))?;
    if amount <= Decimal::ZERO {
        return Ok(None);
    }
    move_funds(ctx, ticker, amount, SPOT, FUNDING)
        .await
        .map(Some)
}

/// Что делает: явный отказ POST вывода после to_funding — та же сумма обратно p2p → spot (тот же Transfer документации).
/// Принимает: тикер, сумму, ошибку отказа вывода. Возвращает: ту же ошибку (код не меняется — ядро видит отказ вывода);
/// возврат не прошёл — в тексте ошибки «деньги на p2p, верните вручную» и запись в журнал (Error). Ошибок своих нет.
pub async fn undo_funding(
    ctx: &Ctx,
    ticker: &str,
    amount: Decimal,
    mut refused: GatewayError,
) -> GatewayError {
    use crate::storage::journal::Level;
    match move_funds(ctx, ticker, amount, FUNDING, SPOT).await {
        Ok(m) => {
            let line = format!("Отказ вывода Bitget ({}) — {m}", refused.message);
            ctx.log(Level::Info, "venue.transfer", line).await;
        }
        Err(e) => {
            let line = format!(
                "возврат {} {ticker} p2p → spot после отказа вывода не прошёл: {} — деньги на p2p, верните вручную",
                amount.normalize(),
                e.message
            );
            ctx.log(Level::Error, "venue.transfer", format!("Bitget: {line}"))
                .await;
            refused.message = format!("{}; {line}", refused.message);
        }
    }
    refused
}

/// Что делает: один перевод через книгу денег сделки (решение 518, gateway/fund_book_run.rs): Moving до POST, успех —
/// вся сумма, отказ — шаг снят, без ответа — Unknown и тревога. Поиска в истории нет: Get Transfer Record
/// (GET /api/v2/spot/account/transferRecords, Classic changelog 29.01.2026) — страница документации с параметрами и
/// полями не прочитана, наличие clientOid в записи не подтверждено (docs/TASKS.md).
/// Принимает: тикер, сумму, счёт-источник, получатель. Возвращает: текст для журнала (с transferId Bitget).
/// Ошибки: сумма не больше нуля, ключи, коды Bitget, OutcomeUnknown (без ответа — не повторяется), запись занята.
pub async fn move_funds(
    ctx: &Ctx,
    ticker: &str,
    amount: Decimal,
    from: &str,
    to: &str,
) -> GatewayResult<String> {
    if amount <= Decimal::ZERO {
        return Err(ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!("Перевод {from} → {to} не отправлен: сумма {amount} {ticker} не больше нуля"),
        )));
    }
    let oid = client_oid()?;
    let mv = crate::gateway::fund_book_run::Move {
        venue: ctx.venue().0,
        ticker: ticker.into(),
        from: from.into(),
        to: to.into(),
        amount,
        dest: if to == FUNDING { Dest::WithdrawAcc } else { Dest::TradingAcc },
        client_id: oid.clone(),
    };
    let search = crate::gateway::fund_book_run::search_of(&ctx.settings, ctx.at());
    let body = json!({
        "fromType": from,
        "toType": to,
        "amount": amount.normalize().to_string(),
        "coin": ticker,
        "clientOid": oid,
    });
    let sent = async {
        let path = "/api/v2/spot/wallet/transfer";
        let data = rest::signed(ctx, Method::POST, path, vec![], Some(body), Op::Move).await?;
        let id = num::text_opt(&data, "transferId");
        let text = format!(
            "Bitget: {} {ticker} переведено {from} → {to} (transferId {})",
            amount.normalize(),
            id.as_deref().unwrap_or("—")
        );
        Ok((text, id))
    };
    let nf = crate::gateway::fund_book_run::not_applicable;
    crate::gateway::fund_book_run::run_move(mv, sent, nf, search)
        .await
        .map(|(text, _)| text)
}

/// clientOid перевода — 128 случайных бит в hex (32 знака: длина своего ID ордера по Best Practices — до 32; у перевода
/// предел не указан). Ошибка Internal — нет системного источника случайных чисел.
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
