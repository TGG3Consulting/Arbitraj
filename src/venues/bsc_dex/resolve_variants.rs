//! Recover a single execution from the full persisted set of swap hashes and cancellations.
//! Called by resolve::trade after loading the manifest in the signing chain and venue.
use super::{
    ErrorCode, GatewayResult, Parts, PendingRef, SwapCtx, TradeRequest, TradeResult, swap_rebuild,
};
/// All signed swaps and cancellations share a nonce. A missing receipt is insufficient to repeat the swap.
pub(super) async fn trade(
    p: &Parts,
    req: TradeRequest,
    pend: &PendingRef,
    m: &super::super::send::tip_variants::Manifest,
    nonce: Option<u64>,
) -> GatewayResult<Option<TradeResult>> {
    let proof = super::super::send::tip_variants::proof(&p.ctx, m).await?;
    if req.deal_id != proof.request.deal_id
        || req.venue != proof.request.venue
        || req.side != proof.request.side
        || req.asset != proof.request.asset
    {
        return Err(p.ctx.err(
            ErrorCode::OutcomeUnknown,
            "signed swap variants: deal identity differs",
        ));
    }
    let req = proof.request;
    let mut c = SwapCtx::of(pend)
        .filter(SwapCtx::complete)
        .unwrap_or(proof.parse);
    if c.wallet != Some(m.wallet) || nonce != Some(m.nonce) {
        return Err(p.ctx.err(
            ErrorCode::OutcomeUnknown,
            "signed swap variants: wallet or nonce differs",
        ));
    }
    let hashes = m.hashes();
    if let Some((i, r)) = super::super::send::receipt::find(&p.ctx, &hashes).await? {
        let actual = hashes[i];
        if r.transaction_hash != Some(actual) {
            return Err(p.ctx.err(
                ErrorCode::OutcomeUnknown,
                "signed swap variants: wrong receipt hash",
            ));
        }
        let mut c = c;
        let Some(template) = c.chain.as_mut() else {
            return Err(p.ctx.err(
                ErrorCode::OutcomeUnknown,
                "signed swap variants: missing chain context",
            ));
        };
        m.apply(&r, template)
            .map_err(|why| p.ctx.err(ErrorCode::OutcomeUnknown, why))?;
        let fact = template.clone();
        super::super::send::tip_variants::record(&p.ctx, m, &r, None).await?;
        super::super::exec::market_receipt::included(&mut c, &p.ctx, actual, nonce, &r).await?;
        let mut out = swap_rebuild::rebuild(&p.ctx, req, &c, actual, r);
        let chain = match &mut out {
            Ok(t) => t.chain.as_mut(),
            Err(e) => e.tx.as_deref_mut(),
        };
        if let Some(chain) = chain {
            chain.tip_bnb = fact.tip_bnb;
            chain.tip_hash = None;
            chain.tip_gas_bnb = None;
        }
        if !matches!(&out, Err(e) if e.code == ErrorCode::OutcomeUnknown) {
            super::release_if_ours(p, m.root, nonce, false).await;
        }
        return out.map(Some);
    }
    let cancels = c.cancels.get_or_insert_with(Vec::new);
    for h in super::super::send::tip_variants::cancels(&p.ctx, m).await? {
        if !cancels.contains(&h) {
            cancels.push(h);
        }
    }
    if let Some((i, r)) = super::super::send::receipt::find(&p.ctx, cancels).await? {
        let cancelled = cancels[i];
        if r.transaction_hash != Some(cancelled) {
            return Err(p.ctx.err(
                ErrorCode::OutcomeUnknown,
                "signed swap variants: wrong cancel receipt hash",
            ));
        }
        let (_, decision) = super::super::resolve_single::verdict(p, &c, (m.root, nonce)).await?;
        if let super::super::exec::single_rebuild::Verdict::Cancelled(h, _) = decision {
            if h == cancelled {
                super::super::send::tip_variants::record(&p.ctx, m, &r, Some(h)).await?;
                let queue = super::release_if_ours(p, m.root, nonce, false).await;
                return super::super::exec::single_rebuild::cancelled(
                    &p.ctx,
                    &c,
                    m.root,
                    (h, r),
                    &queue,
                )
                .map(Some);
            }
        }
    }
    Ok(None)
}
