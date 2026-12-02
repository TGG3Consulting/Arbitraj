//! Подтверждения лотов сохраняются на обновлении Wallet, вне расчёта и выставления ордера.
use super::{ctx::Ctx, denomination::Units};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

pub(super) async fn reconcile(
    ctx: &Ctx,
    urls: &[String],
    prior: Option<Option<String>>,
    listing: &mut Units,
) -> GatewayResult<Option<String>> {
    let state_error =
        |message: String| ctx.tag(GatewayError::new(ErrorCode::Internal, None, message));
    let db = ctx.journal.db();
    // Разные REST-адреса могут вести на разные рынки. В базу попадает только хеш.
    let scope = alloy_primitives::keccak256(
        serde_json::to_vec(urls).map_err(|e| state_error(e.to_string()))?,
    )
    .to_string();
    let stored = match prior {
        Some(body) => body,
        None => crate::storage::venue_state::load(db, super::ctx::ID, "wallet-units-v1", &scope)
            .await
            .map_err(|e| state_error(e.to_string()))?,
    };
    let mut units = match &stored {
        Some(raw) => {
            serde_json::from_str(raw).map_err(|e| state_error(format!("wallet-units: {e}")))?
        }
        None => Vec::new(),
    };
    listing.reconcile(&mut units);
    let body = serde_json::to_string(&units).map_err(|e| state_error(e.to_string()))?;
    let saved_units = if units.is_empty() && stored.is_none() {
        None
    } else {
        Some(body)
    };
    if let Some(body) = saved_units.as_ref().filter(|s| Some(*s) != stored.as_ref()) {
        crate::storage::venue_state::save(
            db,
            super::ctx::ID,
            "wallet-units-v1",
            &scope,
            body.clone(),
        )
        .await
        .map_err(|e| state_error(e.to_string()))?;
    }
    Ok(saved_units)
}
