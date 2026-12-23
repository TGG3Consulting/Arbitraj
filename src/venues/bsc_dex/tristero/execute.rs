//! Исполнение билета Tristero: сверка поручения с ордером (монета, объём, гарантированный минимум против худшей цены),
//! запись денежного шага с ордером ДО публикации (settlement_intent before_send — после перезапуска исход решает
//! recovery.rs), подпись EIP-712 в памяти и одна публикация POST /orders (docs «Submit an order»). Ответ API на исход не
//! влияет: исход — только цепью (recovery.rs reconcile): исполнен — переводы кошелька; не исполнен — nonce свободен
//! после срока; до срока — «исход неизвестен» с «чем найти» (ядро досверит через resolve.rs).
//! Транзакций кошелёк не отправляет (газ платит филлер) — очередь nonce кошелька не занимается.
//! Кто вызывает: venue.rs execute (RouteMode::Tristero(Some(id))). От чего зависит: book.rs, ledger.rs, client.rs,
//! recovery.rs, wire.rs. Настройки: tristero.trading.
use super::{LABEL, client, enabled, ledger::{Marker, identity}, recovery};
use crate::{
    core::types::{Side, TradeRequest, TradeResult},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        settlement_intent as intent,
    },
    venues::bsc_dex::{num, parts::Parts, quote::white_state, wallet::signer},
};
use alloy::signers::SignerSync;
use alloy_primitives::B256;
use rust_decimal::Decimal;

/// Что делает: исполняет билет. Принимает: части, поручение ядра, id билета (digest). Возвращает: итог по цепи.
/// Ошибки: QuoteMismatch — условия разошлись до публикации; OutcomeUnknown (с «чем найти») — ордер опубликован, исход
/// ещё не решён цепью.
pub(in crate::venues::bsc_dex) async fn trade(p: &Parts, r: TradeRequest, id: B256) -> GatewayResult<TradeResult> {
    let ctx = &p.ctx;
    if let Some(done) = recovery::prior(p, &r).await? {
        return Ok(done);
    }
    let bad = || ctx.err(ErrorCode::QuoteMismatch, "Tristero: кошелёк, монета, объём, предел цены или срок ордера изменились");
    let wallet = signer::signer(ctx)?;
    let who = wallet.address();
    let t = p.ext.tristero.take(who, id).ok_or_else(bad)?;
    let o = &t.order;
    let limit = r.qty.checked_mul(r.worst_price).filter(|v| *v > Decimal::ZERO).ok_or_else(bad)?;
    let floor = r.remeasure.as_ref().map_or(limit, |s| s.floor.max(limit));
    let worst = num::to_decimal(o.q.min_quantity, t.decimals.1).ok_or_else(bad)?;
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    if !enabled(ctx) || ctx.settings.generation() != t.generation || r.side != Side::Sell || r.qty != t.qty
        || r.asset.contract != Some(o.q.src) || p.tokens.usdt(ctx)? != o.q.dst || o.owner != who
        || worst < floor || o.q.deadline <= now || r.venue != ctx.venue()
        || r.remeasure.as_ref().is_some_and(|s| !s.any_executor)
    {
        return Err(bad());
    }
    let key = identity(ctx, &r).ok_or_else(bad)?;
    let h = white_state::head(ctx, "latest").await?;
    let marker = Marker {
        key: key.clone(), account: ctx.bound()?.to_string(), order: o.clone(), side: r.side, qty: t.qty,
        decimals: t.decimals, start: h.number.to(), digest: id,
    };
    if o.digest() != id {
        return Err(bad());
    }
    let pending = marker.pending();
    let db = ctx.journal.db();
    intent::scope(db, &key, intent::Request::Order(Box::new(r.clone())), intent::before_send(&pending)).await?;
    let signature = wallet.sign_hash_sync(&id).map_err(|_| bad())?;
    // Ответ публикации не решает исход (суд 23.12): ошибка сети или отказ API — тоже «ждём цепь до срока».
    if let Err(e) = client::post(ctx, "/orders", &o.body(&signature.to_string())).await {
        crate::venues::bsc_dex::rfq_skip::note(p, LABEL, &format!("публикация ордера: {}", e.message));
    }
    recovery::reconcile(p, r, &pending).await?.ok_or_else(|| {
        ctx.err(ErrorCode::OutcomeUnknown, "Tristero: ордер опубликован, исход решит цепь (Permit2 nonce и переводы кошелька)")
            .pending(pending.clone())
    })
}
