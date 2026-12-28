//! Исполнение одной котировки Swaap / Renegade с кошелька сделки (как dexalot/trade.rs): сверка поручения с
//! котировкой (монета, объём, худшая цена против худших пределов доказательства), бронь nonce, свежая сверка роли и
//! симуляция, отправка через hashflow::native_send (хеш и nonce в SQLite до первой передачи — settlement_intent),
//! сверка квитанции (proof.rs included) и итог по фактам квитанции (exec/result.rs).
//! Кто вызывает: hashflow/execute.rs send_selected (после prior()). От чего зависит: rfq_api/{book, proof, roles}.rs,
//! exec/txs.rs, exec/result.rs, hashflow/dispatch.rs.
//! Настройки: *.trading, *.min_validity_ms (через enabled / timely), *.gas_budget_native (Gate в dispatch.rs).
use super::{book::Ticket, enabled, roles, timely};
use crate::{
    core::types::{Side, TradeRequest, TradeResult, TxOutcome},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        events::MarketEvent,
    },
    venues::bsc_dex::{exec, hashflow, num, parts::Parts, quote::white_state, wallet},
};
use alloy_primitives::U256;
use rust_decimal::Decimal;

/// Что делает: отправляет котировку. Принимает: части, поручение ядра, билет из книги (take). Возвращает: итог сделки.
/// Ошибки: NoRoute — условия разошлись (до отправки), OutcomeUnknown — исход после отправки требует сверки.
pub(in crate::venues::bsc_dex) async fn trade(p: &Parts, req: TradeRequest, t: &Ticket) -> GatewayResult<TradeResult> {
    let ctx = &p.ctx;
    ctx.bound()?;
    let k = t.proof.kind;
    let label = k.label();
    let reject = || ctx.err(ErrorCode::NoRoute, format!("Условия котировки {label} не совпадают с торговым поручением"));
    let valid = || enabled(ctx, k) && ctx.settings.generation() == t.generation && timely(ctx, k, t.proof.expiry);
    let who = wallet::signer::address(ctx)?;
    let coin = req.asset.contract.ok_or_else(reject)?;
    let stable = p.tokens.usdt(ctx)?;
    let buy = req.side == Side::Buy;
    let pair = if buy { (stable, coin) } else { (coin, stable) };
    let (asset, _, cd, sd) = t.sides(buy);
    let bound = req.qty.checked_mul(req.worst_price.get()).filter(|n| *n > Decimal::ZERO).ok_or_else(reject)?;
    // Худшие пределы доказательства (с допуском Swaap): покупка — дебет не выше bound, продажа — выход не ниже.
    let worst_debit = num::to_decimal(t.proof.amount, if buy { sd } else { cd }).ok_or_else(reject)?;
    let worst_out = num::to_decimal(t.proof.minimum, if buy { cd } else { sd }).ok_or_else(reject)?;
    let floor = req.remeasure.as_ref().map_or(bound, |r| bound.max(r.floor));
    if !valid()
        || req.venue != ctx.venue()
        || req.remeasure.as_ref().is_some_and(|r| !r.any_executor)
        || who != t.proof.call.payer
        || pair != (t.proof.input, t.proof.output)
        || num::to_decimal(asset, cd) != Some(req.qty)
        || (if buy { worst_debit > bound || worst_out < req.qty } else { worst_debit != req.qty || worst_out < floor })
    {
        return Err(reject());
    }
    let env = p.env();
    let hold = env
        .inflows
        .swap(ctx, pair.1, &|text| {
            env.stats.emit(MarketEvent::Notice { venue: ctx.venue(), code: "dex.swap_waits_inflow".into(), text })
        })
        .await?;
    let slot = p.nonces.acquire_as(ctx, "обмен по заявке RFQ", &req.deal_id).await?;
    if slot.from != who || !valid() {
        return Err(reject());
    }
    let h = white_state::head(ctx, "latest").await?;
    let role = roles::find(ctx, k, t.proof.router.addr)?;
    if role != t.proof.router {
        return Err(reject());
    }
    role.check(ctx, &h.selector()).await?;
    let (spent, received, _) = t.proof.measure(ctx, h, &t.data).await?;
    if (spent, received) != (t.spent, t.received) || !valid() {
        return Err(reject());
    }
    let decs = (cd, sd);
    let mut parse = exec::swap_ctx::SwapCtx::swap(who, pair, decs, &[], None, None);
    let boxed = Some(Box::new(t.proof.clone()));
    match k {
        super::Kind::Swaap => parse.swaap = boxed,
        super::Kind::Renegade => parse.renegade = boxed,
    }
    parse.who = Some(label.into());
    let raw = exec::txs::send(&env, &slot, t.proof.call.module, t.data.clone(), U256::ZERO, exec::txs::Goal::Quote, Some(hold));
    let done = hashflow::native_send(p, &req, t.proof.expiry, t.generation, &parse, raw).await?;
    if matches!(done.chain.outcome, TxOutcome::Included | TxOutcome::Reverted) {
        let r = done.receipt.as_ref().ok_or_else(|| {
            parse.attach(ctx.err(ErrorCode::OutcomeUnknown, format!("Нет исходной квитанции {label}")).with_tx(done.chain.clone()))
        })?;
        t.proof
            .included(ctx, done.chain.hash, done.chain.nonce, r)
            .await
            .map_err(|e| parse.attach(e.with_tx(done.chain.clone())))?;
    }
    exec::result::by(
        exec::result::with_native_fact(ctx, req, done, who, pair, decs, &[], Some(&parse)).map_err(|e| parse.attach(e)),
        label,
    )
}
