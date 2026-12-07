//! Reconcile only persisted, positively identified fixed transfers against the canonical chain.
use super::*;
async fn settle(ctx: &Ctx, i: Intent, check_other: bool) -> GatewayResult<()> {
    let Some(r) = receipt::read(ctx, i.hash).await? else {
        if check_other {
            superseded::reconcile(ctx, &i).await?;
        }
        return Ok(());
    };
    canonical_receipt::verify(ctx, i.hash, &r).await?;
    let Some(t) =
        rpc::call::<Option<Transfer>>(ctx, "eth_getTransactionByHash", json!([i.hash])).await?
    else {
        return Ok(());
    };
    let f = confirmed(&i, &t, &r)
        .ok_or_else(|| db_err(ctx, "receipt disagrees with signed transfer"))?;
    ctx.journal
        .db()
        .ledger()
        .write(move |c| publish(c, &i, &f))
        .await
        .map_err(|e| db_err(ctx, e))
}

/// A bounded, rotating page prevents an absent transfer from starving other deals;
/// the network is only consulted for actual outstanding, signed transfers.
pub(crate) async fn run(ctx: Ctx) {
    let mut cursor = String::new();
    let mut changes = ctx.settings.subscribe();
    let mut inserted = NEW_INTENT.subscribe();
    let mut last_error = None;
    let mut verify_index = 0usize;
    loop {
        let Some(interval) = ctx.int("dex.quoter_check_s").ok().filter(|s| *s > 0) else {
            if matches!(
                changes.recv().await,
                Err(tokio::sync::broadcast::error::RecvError::Closed)
            ) {
                return;
            }
            continue;
        };
        if let Some(chain) = ctx.chain_id() {
            let prefix = format!("{chain}/{}/", ctx.place.id);
            let start = if cursor.starts_with(&prefix) {
                cursor.clone()
            } else {
                prefix.clone()
            };
            let end = format!("{prefix}~");
            let page=ctx.journal.db().ledger().read(move |c|{
                let mut s=c.prepare("SELECT id,body FROM core_state WHERE kind=?1 AND id>?2 AND id<?3 ORDER BY id LIMIT 32")?;
                let rows=s.query_map(params![WAIT,start,end],|r|Ok((r.get::<_,String>(0)?,decode::<Intent>(&r.get::<_,String>(1)?)?)))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()
            }).await;
            if let Ok(rows) = page {
                if rows.is_empty() && cursor.is_empty() {
                    // All settings combinations, including matrix-only, stay idle until a fixed intent exists.
                    let _ = inserted.changed().await;
                    continue;
                }
                let more = rows.len() == 32;
                let selected =
                    (!rows.is_empty()).then(|| rows[verify_index % rows.len()].0.clone());
                if !more {
                    verify_index = verify_index.wrapping_add(1);
                }
                for (id, i) in rows {
                    let check_other = selected.as_ref() == Some(&id);
                    cursor = id;
                    let hash = i.hash;
                    if let Err(e) = settle(&ctx, i, check_other).await {
                        let why = format!("fixed tip {hash}: {}", e.message);
                        if last_error.as_ref() != Some(&why) {
                            ctx.log(
                                crate::storage::journal::Level::Warn,
                                "send.tip_recovery",
                                why.clone(),
                                None,
                            )
                            .await;
                            last_error = Some(why);
                        }
                    }
                }
                if !more {
                    cursor.clear();
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
    }
}
