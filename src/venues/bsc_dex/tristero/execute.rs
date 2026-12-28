//! Исполнение билета Tristero: сверка поручения с ордером, затем под очередью кошелька — повторная проверка условий
//! (check.rs: шлюз подписи, код роутера, баланс, разрешение, nonce, остаток срока), запись денежного шага ДО публикации
//! (settlement_intent before_send), подпись EIP-712 в памяти и одна публикация POST /orders/. Ответ API на исход не влияет.
//! Дальше вызов сам ждёт исход цепью (recovery.rs) с шагом risk.outcome_poll_s не дольше срока ордера с запасом (В2
//! критики 23.12.2026): обычная сделка заканчивается здесь, без паузы кошелька. «Исход неизвестен» — только если цепь
//! не прочитана до предела или противоречит ордеру (решает человек).
//! Транзакций кошелёк не отправляет (газ платит филлер); очередь занята только на время проверки и публикации.
//! Кто вызывает: ext_source/trade.rs order (RouteMode::Tristero(Some(id))) после prior.rs. От чего зависит: book.rs,
//! check.rs, ledger.rs, client.rs, recovery.rs, wire.rs, storage/tristero_orders.rs. Настройки: tristero.trading,
//! tristero.settle_margin_s, risk.outcome_poll_s.
use super::{
    LABEL,
    book::Ticket,
    check, client, enabled,
    ledger::{Marker, identity},
    recovery,
};
use crate::{
    core::types::{Side, TradeRequest, TradeResult},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        pending::PendingRef,
        settlement_intent as intent,
    },
    venues::bsc_dex::{num, parts::Parts, quote::white_state, rfq_skip, wallet::signer},
};
use alloy::signers::SignerSync;
use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;
use std::time::Duration;

fn now() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

/// Что делает: отвечает ли билет поручению ядра: монета, объём, предел цены, кошелёк, площадка. Ошибок нет.
fn fits(p: &Parts, r: &TradeRequest, t: &Ticket, who: Address) -> Option<()> {
    let o = &t.order;
    let limit = r.qty.checked_mul(r.worst_price.get()).filter(|v| *v > Decimal::ZERO)?;
    let floor = r.remeasure.as_ref().map_or(limit, |s| s.floor.max(limit));
    let worst = num::to_decimal(o.q.min_quantity, t.decimals.1)?;
    let ours = r.side == Side::Sell && r.qty == t.qty && r.venue == p.ctx.venue() && o.owner == who;
    let pair = r.asset.contract == Some(o.q.src) && p.tokens.usdt(&p.ctx).ok()? == o.q.dst;
    let any = r.remeasure.as_ref().is_none_or(|s| s.any_executor);
    (ours && pair && any && worst >= floor && enabled(&p.ctx) && p.ctx.settings.generation() == t.generation).then_some(())
}

/// Что делает: исполняет билет. Принимает: части, поручение ядра, id билета (digest). Возвращает: итог по цепи.
/// Ошибки: QuoteMismatch — условия разошлись, подпись не публиковалась; OutcomeUnknown (с «чем найти») — ордер
/// опубликован, а исход цепью до предела не решён.
pub(in crate::venues::bsc_dex) async fn trade(p: &Parts, r: TradeRequest, id: B256) -> GatewayResult<TradeResult> {
    let ctx = &p.ctx;
    let bad = |why: &str| ctx.err(ErrorCode::QuoteMismatch, format!("Tristero: {why}"));
    let changed = || bad("кошелёк, монета, объём, предел цены или настройки изменились");
    let wallet = signer::signer(ctx)?;
    let who = wallet.address();
    let t = p.ext.tristero.take(who, id).ok_or_else(changed)?;
    fits(p, &r, &t, who).ok_or_else(changed)?;
    let o = &t.order;
    let key = identity(ctx, &r).ok_or_else(changed)?;
    let slot = p.nonces.acquire_as(ctx, "обмен Tristero", &r.deal_id).await?;
    let h = white_state::head(ctx, "latest").await?;
    check::eligible(ctx, o, h).await.map_err(|why| bad(&why))?;
    check::untaxed(p.quoting().checks.coin_of(&r.asset).map(|c| c.taxes).as_ref()).map_err(|why| bad(&why))?;
    if slot.from != who || o.digest() != id || fits(p, &r, &t, who).is_none() {
        return Err(changed());
    }
    let marker = Marker {
        key: key.clone(), account: ctx.bound()?.to_string(), order: o.clone(), side: r.side, qty: t.qty,
        decimals: t.decimals, start: h.number.to(), digest: id,
    };
    let (db, pending) = (ctx.journal.db(), marker.pending());
    // Регистрация в памяти — раньше любого ожидания записи и публикации: параллельная попытка увидит ключ занятым.
    let taken = || ctx.err(ErrorCode::OutcomeUnknown, "Tristero: ордер этой сделки уже записывается или учёт повреждён");
    let writing = db.ledger().orders.tristero.begin(&key, marker.row(&r.deal_id)).ok_or_else(taken)?;
    let signature = wallet.sign_hash_sync(&id).map_err(|_| changed())?;
    intent::scope(db, &key, intent::Request::Order(Box::new(r.clone())), intent::before_send(&pending)).await?;
    writing.recorded();
    if let Err(e) = client::post(ctx, "/orders/", &o.body(&signature.to_string())).await {
        rfq_skip::note(p, LABEL, &format!("публикация ордера: {}", e.message));
    }
    drop(slot);
    wait(p, &r, &pending, o.q.deadline).await
}

/// Что делает: ждёт исход опубликованного ордера цепью до срока с запасом. Ошибки: OutcomeUnknown с «чем найти».
async fn wait(p: &Parts, r: &TradeRequest, pend: &PendingRef, deadline: u64) -> GatewayResult<TradeResult> {
    let ctx = &p.ctx;
    let unread = |e: crate::gateway::errors::GatewayError| recovery::unknown(ctx, pend, &e.message);
    let every = ctx.int("risk.outcome_poll_s").map_err(unread)?;
    let margin = ctx.int("tristero.settle_margin_s").map_err(unread)?;
    // Голова может отстать от часов на один шаг опроса — ещё шаг после срока с запасом.
    let limit = deadline.saturating_add(margin).saturating_add(every);
    let mut why = String::from("Tristero: ордер опубликован, исход цепью не решён");
    loop {
        match recovery::reconcile(p, r.clone(), pend).await {
            Ok(Some(done)) => return Ok(done),
            Ok(None) => {}
            Err(mut e) if e.code == ErrorCode::NotApplicable => {
                e.code = ErrorCode::OutcomeUnknown;
                return Err(e);
            }
            Err(e) => why = e.message,
        }
        if now() > limit {
            return Err(ctx.err(ErrorCode::OutcomeUnknown, why).pending(pend.clone()));
        }
        tokio::time::sleep(Duration::from_secs(every)).await;
    }
}
