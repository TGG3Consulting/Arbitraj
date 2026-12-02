//! A signed bare root is written while the normal preflight is in progress.
//! A cancelled caller cannot strand an unobserved SQLite writer or release its wallet lock.
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::venues::bsc_dex::{
    ctx::Ctx,
    send::tip_variants::{self, Manifest},
    wallet::nonce::Slot,
};
use alloy_primitives::B256;
use tokio::sync::oneshot;

struct Ready {
    result: GatewayResult<Option<Manifest>>,
    #[cfg(test)]
    finished: chrono::DateTime<chrono::Utc>,
}

pub(super) struct Claim {
    ready: oneshot::Receiver<Ready>,
    wire: oneshot::Sender<()>,
    root: B256,
    nonce: u64,
}

fn unknown(root: B256, nonce: u64, error: GatewayError) -> GatewayError {
    if error.code != ErrorCode::OutcomeUnknown {
        return error;
    }
    error.pending(crate::gateway::pending::PendingRef {
        venue_ref: Some(root.to_string()),
        nonce: Some(nonce),
        ..Default::default()
    })
}

impl Claim {
    pub(super) fn start(ctx: &Ctx, slot: &Slot, root: B256, nonce: u64) -> Self {
        let claim = tip_variants::root_claim(ctx, root, slot.from, nonce);
        let hold = slot.hold();
        let ctx = ctx.clone();
        let (report, ready) = oneshot::channel();
        let (wire, decision) = oneshot::channel();
        #[cfg(test)]
        crate::venues::bsc_dex::send::benchmark_phase("phase.claim_start");
        tokio::spawn(async move {
            let result = claim.await;
            let registered = match &result {
                Ok(m) => {
                    hold.halt(
                        "Ожидается исход свопа с вариантами чаевых".into(),
                        nonce,
                        root,
                    );
                    Some(m.clone())
                }
                Err(e) if e.code == ErrorCode::OutcomeUnknown => {
                    // The row may already belong to a previous attempt which reached a channel.
                    hold.halt(e.message.clone(), nonce, root);
                    None
                }
                _ => None,
            };
            let result = match result {
                Ok(m) => Ok(Some(m)),
                Err(e) if e.code == ErrorCode::NotConfigured => Ok(None),
                Err(e) => Err(unknown(root, nonce, e)),
            };
            let _ = report.send(Ready {
                result,
                #[cfg(test)]
                finished: chrono::Utc::now(),
            });
            if let Some(m) = registered
                && decision.await.is_err()
            {
                // No transport could have started. Keep the actual wallet mutex until both database and memory
                // release the same reservation. If the database fails, leave the wallet halted for reconciliation.
                match tip_variants::release_unsent(&ctx, &m).await {
                    Ok(()) => {
                        hold.queue_ref().release_if(root);
                    }
                    Err(e) => {
                        ctx.log(
                            crate::storage::journal::Level::Error,
                            "send.root_release",
                            e.message,
                            None,
                        )
                        .await;
                    }
                }
            }
        });
        Self {
            ready,
            wire,
            root,
            nonce,
        }
    }

    pub(super) async fn ready(&mut self, ctx: &Ctx) -> GatewayResult<Option<Manifest>> {
        let received = (&mut self.ready).await.map_err(|_| self.lost(ctx))?;
        #[cfg(test)]
        let _ = crate::venues::bsc_dex::send::MEASURE_POSTS.try_with(|times| {
            times
                .lock()
                .unwrap()
                .push(("phase.claim_done", received.finished));
        });
        received.result
    }

    fn lost(&self, ctx: &Ctx) -> GatewayError {
        unknown(
            self.root,
            self.nonce,
            ctx.err(
                ErrorCode::OutcomeUnknown,
                "Неизвестен исход регистрации подписанного свопа",
            ),
        )
    }

    /// Called just before polling the first transport, with no await in between.
    pub(super) fn permit(self, ctx: &Ctx) -> GatewayResult<()> {
        let Self {
            wire, root, nonce, ..
        } = self;
        wire.send(()).map_err(|()| {
            unknown(
                root,
                nonce,
                ctx.err(
                    ErrorCode::OutcomeUnknown,
                    "Не удалось подтвердить регистрацию до отправки",
                ),
            )
        })
    }
}
#[cfg(test)]
#[path = "early_root_tests.rs"]
mod tests;
