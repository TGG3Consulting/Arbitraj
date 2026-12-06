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
    pub(super) fn start(
        ctx: &Ctx,
        slot: &Slot,
        root: B256,
        nonce: u64,
        snapshot: tip_variants::InlineSnapshot,
    ) -> Self {
        let claim = tip_variants::root_claim_inline(ctx, root, slot.from, nonce, snapshot);
        let hold = slot.hold();
        let ctx = ctx.clone();
        let (report, ready) = oneshot::channel();
        let (wire, decision) = oneshot::channel();
        #[cfg(test)]
        crate::venues::bsc_dex::send::benchmark_phase("phase.claim_start");
        // Решение 502: класс срочности родителя (Trade на пути сделки) — в задачу (task_local не наследуется).
        tokio::spawn(crate::gateway::urgency::inherit(async move {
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
                match tip_variants::release_owned_unsent(&ctx, &m).await {
                    Ok(false) => {}
                    Ok(true) => {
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
        }));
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

    pub(super) async fn transport<T>(self, future: impl std::future::Future<Output = T>) -> T {
        let permit = Permit {
            wire: Some(self.wire),
            root: self.root,
            nonce: self.nonce,
            error: None,
        };
        FIRST_POST
            .scope(std::cell::RefCell::new(permit), future)
            .await
    }
}

struct Permit {
    wire: Option<oneshot::Sender<()>>,
    root: B256,
    nonce: u64,
    error: Option<GatewayError>,
}

tokio::task_local! { static FIRST_POST: std::cell::RefCell<Permit>; }

pub(in crate::venues::bsc_dex) fn root_transport_active() -> bool {
    FIRST_POST.try_with(|_| ()).is_ok()
}

/// Runs only after local preparation and immediately before the actual channel HTTP transport.
/// Probes, receipt queries, legacy sends and other RPC requests have no active payment permit.
pub(in crate::venues::bsc_dex) fn before_post(ctx: &Ctx) -> GatewayResult<()> {
    crate::venues::bsc_dex::exec::direct_claim::before_post();
    FIRST_POST
        .try_with(|gate| {
            let mut gate = gate.borrow_mut();
            if let Some(error) = &gate.error {
                return Err(error.clone());
            }
            if let Some(wire) = gate.wire.take()
                && wire.send(()).is_err()
            {
                let error = unknown(
                    gate.root,
                    gate.nonce,
                    ctx.err(
                        ErrorCode::OutcomeUnknown,
                        "Не удалось подтвердить регистрацию до отправки",
                    ),
                );
                gate.error = Some(error.clone());
                return Err(error);
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}
#[cfg(test)]
#[path = "early_root_tests.rs"]
mod tests;
