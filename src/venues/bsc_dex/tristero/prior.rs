//! Прежний ордер Tristero той же сделки — до ЛЮБОГО нового маршрута (Б2, Б3 критики 23.12.2026). Пока подпись жива или
//! исход не решён, ни бот, ни «Продать», ни вывод не трогают эти монеты другим путём. Ордеров нет — без обращения к базе
//! (индекс storage/tristero_orders.rs).
//! - исход не решён — «исход неизвестен» с «чем найти» (ядро выясняет);
//! - «не исполнен» — попытка в архив, новая продажа разрешена;
//! - исполнен и уже внесён в продажи сделки — попытка в архив, продаётся остаток;
//! - исполнен, но в сделку не внесён (перезапуск между исполнением и учётом) — то же поручение получает этот итог, а
//!   другое поручение — отказ: иначе выручка пропала бы или учлась дважды.
//!
//! Кто вызывает: ext_source/trade.rs (prior, pending, spare) из venue.rs. От чего зависит: ledger.rs, recovery.rs,
//! storage/tristero_orders.rs. Настройки: нет.
use super::{
    ledger::{held, identity, readable, same},
    recovery::{reconcile, unknown},
};
use crate::{
    core::types::{Asset, TradeRequest, TradeResult},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        pending::PendingRef,
        settlement_intent::{self as intent, Entry, Outcome, Request},
    },
    storage::tristero_orders::credited,
    venues::bsc_dex::{ctx::Ctx, num, parts::Parts, pools::dagrow, wallet::signer},
};
use rust_decimal::Decimal;

/// Запись шага и её поручение. Ошибки: OutcomeUnknown — учёт не прочитан или запись ещё не подтверждена.
async fn entry(ctx: &Ctx, key: &str) -> GatewayResult<(Entry, TradeRequest)> {
    let lost = |why: String| ctx.err(ErrorCode::OutcomeUnknown, format!("Tristero: {why}"));
    let e = intent::load(ctx.journal.db(), key)
        .await
        .map_err(|why| lost(format!("запись ордера в учёте не читается — нужна ручная проверка: {why}")))?
        .ok_or_else(|| lost("ордер этой сделки ещё записывается".into()))?;
    let r = match &e.operation {
        Request::Order(r) => (**r).clone(),
        Request::Withdrawal(_) => return Err(lost("запись шага — не ордер".into())),
    };
    Ok((e, r))
}

/// Что делает: закончена ли попытка так, что её итог больше никому не нужен: не исполнена или уже в продажах сделки.
async fn finished(ctx: &Ctx, e: &Entry, deal: &str) -> GatewayResult<bool> {
    let Some(Outcome::Order(f)) = &e.result else { return Ok(false) };
    if f.trade.filled_qty <= Decimal::ZERO {
        return Ok(true);
    }
    let (deal, tx) = (deal.to_owned(), f.trade.venue_ref.clone());
    ctx.journal
        .db()
        .ledger()
        .read(move |c| credited(c, &deal, &tx))
        .await
        .map_err(|e| ctx.err(ErrorCode::OutcomeUnknown, format!("Tristero: продажи сделки не прочитаны: {e}")))
}

/// Что делает: законченная попытка уходит в архив под своим digest, ключ сделки свободен. Ошибки: OutcomeUnknown.
async fn archive(ctx: &Ctx, key: &str) -> GatewayResult<()> {
    let (e, _) = entry(ctx, key).await?;
    let db = ctx.journal.db();
    intent::archive_attempt(db, key, &e, "Tristero: итог окончательный, следующая попытка — новой записью")
        .await
        .map_err(|why| unknown(ctx, &e.lookup, &format!("прошлая попытка не ушла в архив: {why}")))?;
    db.ledger().orders.tristero.forget(key);
    Ok(())
}

/// Что делает: прежний ордер сделки до новой продажи (см. шапку). Возвращает: None — путь свободен; Some — итог
/// прежнего ордера на то же поручение. Ошибки: OutcomeUnknown — продавать нельзя.
pub(in crate::venues::bsc_dex) async fn prior(p: &Parts, r: &TradeRequest) -> GatewayResult<Option<TradeResult>> {
    let ctx = &p.ctx;
    let index = &ctx.journal.db().ledger().orders.tristero;
    if index.is_empty() {
        return Ok(None);
    }
    let Some(key) = identity(ctx, r).filter(|k| index.contains(k)) else { return Ok(None) };
    let (e, saved) = entry(ctx, &key).await?;
    if finished(ctx, &e, &r.deal_id).await? {
        archive(ctx, &key).await?;
        return Ok(None);
    }
    let done = match reconcile(p, saved.clone(), &e.lookup).await {
        Ok(Some(t)) => t,
        Ok(None) => return Err(unknown(ctx, &e.lookup, "подпись прежнего ордера сделки ещё действует")),
        Err(mut why) => {
            why.code = ErrorCode::OutcomeUnknown;
            return Err(why);
        }
    };
    if done.filled_qty <= Decimal::ZERO {
        archive(ctx, &key).await?;
        return Ok(None);
    }
    if !same(&saved, r) {
        return Err(unknown(ctx, &e.lookup, "прежний ордер сделки исполнен, но в сделку не внесён — новая продажа запрещена"));
    }
    Ok(Some(TradeResult { request: r.clone().paid_as(&saved), ..done }))
}

/// Что делает: запрос и «чем найти» ордера сделки после перезапуска (Venue::pending_for). Возвращает: None — ордера
/// нет или его итог уже в сделке. Ошибки: OutcomeUnknown — учёт не прочитан.
pub(in crate::venues::bsc_dex) async fn pending(p: &Parts, deal: &str) -> GatewayResult<Option<(TradeRequest, PendingRef)>> {
    let ctx = &p.ctx;
    let index = &ctx.journal.db().ledger().orders.tristero;
    let Some(key) = ctx.account.as_deref().and_then(|a| index.of_deal(deal, a)) else { return Ok(None) };
    let (e, r) = entry(ctx, &key).await?;
    let sold = matches!(&e.result, Some(Outcome::Order(f)) if f.trade.filled_qty > Decimal::ZERO);
    let gone = sold && finished(ctx, &e, deal).await?;
    Ok((!gone).then_some((r, e.lookup)))
}

/// Что делает: читаются ли все записи ордеров счёта — если нет, «ничего не записано» говорить нельзя. Ошибки:
/// OutcomeUnknown с причиной.
pub(in crate::venues::bsc_dex) fn complete(p: &Parts) -> GatewayResult<()> {
    readable(&p.ctx, None).map_err(|why| p.ctx.err(ErrorCode::OutcomeUnknown, why))
}

/// Что делает: хватает ли на кошельке монеты сверх той, что под живыми подписями (другая сделка, «Продать» в
/// «Балансах», вывод). Подписей на монету нет — без сети и базы. Ошибки: InsufficientBalance
/// (в том числе нечитаемая запись ордера — В8), узел.
pub(in crate::venues::bsc_dex) async fn spare(p: &Parts, a: &Asset, qty: Decimal) -> GatewayResult<()> {
    let ctx = &p.ctx;
    let Some(coin) = a.contract else { return Ok(()) };
    readable(ctx, Some(coin)).map_err(|why| ctx.err(ErrorCode::InsufficientBalance, why))?;
    let held = held(ctx, coin);
    if held.is_zero() {
        return Ok(());
    }
    let short = || ctx.err(ErrorCode::InsufficientBalance, "Монета под живой подписью Tristero: свободного остатка не хватает — дождитесь исхода ордера");
    let raw = num::to_units(qty, p.tokens.decimals(ctx, coin).await?).ok_or_else(short)?;
    let have = dagrow::balance(ctx, coin, signer::address(ctx)?, &serde_json::json!("latest")).await?;
    if have < raw.saturating_add(held) { Err(short()) } else { Ok(()) }
}
