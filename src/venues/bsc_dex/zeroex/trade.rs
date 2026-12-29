//! Исполнение одной активной котировки с исходного кошелька. Хеш и nonce сохраняются до передачи каналу.
use super::{LABEL, current, enabled, profile, routing::Ticket};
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

pub(in crate::venues::bsc_dex) async fn trade(
    p: &Parts,
    req: TradeRequest,
    t: &Ticket,
) -> GatewayResult<TradeResult> {
    let ctx = &p.ctx;
    ctx.bound()?;
    let reject = || {
        ctx.err(
            ErrorCode::NoRoute,
            "Условия принятой заявки 0x не совпадают с торговым поручением",
        )
    };
    let valid =
        || enabled(ctx) && ctx.settings.generation() == t.generation && current(t.proof.expiry);
    let who = wallet::signer::address(ctx)?;
    let coin = req.asset.contract.ok_or_else(reject)?;
    let stable = p.tokens.usdt(ctx)?;
    let buy = req.side == Side::Buy;
    let pair = if buy { (stable, coin) } else { (coin, stable) };
    let (asset, cash, cd, sd) = t.units(buy);
    let bound = req
        .qty
        .checked_mul(req.worst_price.get())
        .filter(|n| *n > Decimal::ZERO)
        .ok_or_else(reject)?;
    let money = num::to_decimal(cash, sd).ok_or_else(reject)?;
    // Модуль 0x переводит только ERC20 (value = 0): нативная монета сети им не оплачивается (аудит RFQ п.7).
    if !valid()
        || exec::native::is_native(ctx, &req.asset)
        || req.venue != ctx.venue()
        || req.remeasure.as_ref().is_some_and(|r| !r.any_executor)
        || who != t.proof.call.payer
        || pair != (t.proof.input, t.proof.output)
        || num::to_decimal(asset, cd) != Some(req.qty)
        || (if buy {
            money > bound
        } else {
            money < req.remeasure.as_ref().map_or(bound, |r| bound.max(r.floor))
        })
    {
        return Err(reject());
    }
    // Минимум, вошедший в подписываемый calldata, обеспечивает и выставленную цену сделки.
    let required = if buy {
        req.qty
    } else {
        req.remeasure.as_ref().map_or(bound, |r| bound.max(r.floor))
    };
    if num::to_decimal(t.proof.minimum, if buy { cd } else { sd }).is_none_or(|n| n < required) {
        return Err(reject());
    }
    let env = p.env();
    let hold = env
        .inflows
        .swap(ctx, pair.1, &|text| {
            env.stats.emit(MarketEvent::Notice {
                venue: ctx.venue(),
                code: "dex.swap_waits_inflow".into(),
                text,
            })
        })
        .await?;
    let slot = p.nonces.acquire_as(ctx, "обмен 0x", &req.deal_id).await?;
    if slot.from != who || !valid() {
        return Err(reject());
    }
    let h = white_state::head(ctx, "latest").await?;
    profile::verify(ctx, &h.selector(), t.proof.call.module, t.proof.settler).await?;
    let (received, _) = t.proof.measure(ctx, h, &t.data).await?;
    if received < t.proof.minimum || !valid() {
        return Err(reject());
    }
    let decs = (cd, sd);
    let mut parse = exec::swap_ctx::SwapCtx::swap(who, pair, decs, &[], None, None);
    parse.zeroex = Some(Box::new(t.proof.clone()));
    parse.who = Some(LABEL.into());
    let raw = exec::txs::send(
        &env,
        &slot,
        t.proof.call.module,
        t.data.clone(),
        U256::ZERO,
        exec::txs::Goal::Quote,
        Some(hold),
    );
    let done = hashflow::native_send(p, &req, t.proof.expiry, t.generation, &parse, raw).await?;
    if matches!(
        done.chain.outcome,
        TxOutcome::Included | TxOutcome::Reverted
    ) {
        let r = done.receipt.as_ref().ok_or_else(|| {
            parse.attach(
                ctx.err(ErrorCode::OutcomeUnknown, "Нет исходной квитанции 0x")
                    .with_tx(done.chain.clone()),
            )
        })?;
        t.proof
            .included(ctx, done.chain.hash, done.chain.nonce, r)
            .await
            .map_err(|e| parse.attach(e.with_tx(done.chain.clone())))?;
    }
    exec::result::by(
        exec::result::with_native_fact(ctx, req, done, who, pair, decs, &[], Some(&parse))
            .map_err(|e| parse.attach(e)),
        LABEL,
    )
}
