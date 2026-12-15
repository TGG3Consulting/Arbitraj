//! Before dispatch, register the bare hash, parsing context, and each signed replacement in the ledger.
//! Recovery resolves any registered hash to the same immutable trade.
use super::super::super::{ctx::Ctx, exec::chain_tx};
use super::super::track::Tracked;
use super::{Manifest, TRADE, TradeProof, Variant};
use crate::{
    core::types::{SendMethod, TxOutcome},
    gateway::errors::{ErrorCode, GatewayResult},
};
use alloy_primitives::{Address, B256};
use rusqlite::{Connection, OptionalExtension, params};
const REJECTED: &str = "channel_swap_rejected_generation";
pub(super) const OWNER: &str = "channel_swap_nonce_owner";
const KIND: &str = "channel_swap_manifest";
pub(super) const PROOF: &str = "channel_swap_proof";
const ALIAS: &str = "channel_swap_alias";

pub(super) fn key(chain: u64, venue: &str, hash: B256) -> String {
    format!("{chain}/{venue}/{hash:#x}")
}

pub(super) fn body(c: &Connection, kind: &str, id: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
        params![kind, id],
        |r| r.get(0),
    )
    .optional()
}

pub(super) fn write(c: &Connection, kind: &str, id: &str, data: String) -> rusqlite::Result<()> {
    c.execute("INSERT INTO core_state(kind,id,body,updated_at) VALUES(?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body, updated_at=excluded.updated_at",params![kind,id,data])?;
    Ok(())
}

fn encode(v: &Manifest) -> rusqlite::Result<String> {
    serde_json::to_string(v).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

fn decode(data: String) -> rusqlite::Result<Manifest> {
    serde_json::from_str(&data).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

pub async fn begin(ctx: &Ctx, root: B256, wallet: Address, nonce: u64) -> GatewayResult<Manifest> {
    prepare(ctx, root, wallet, nonce, None, vec![], None).await
}

/// Register the wallet queue and all identifying data in one ledger commit before any POST.
pub async fn begin_reserved(
    ctx: &Ctx,
    root: B256,
    wallet: Address,
    nonce: u64,
) -> GatewayResult<Manifest> {
    begin_reserved_with(ctx, root, wallet, nonce, vec![]).await
}

/// Capture the deal in its caller task before overlapping the root commit with the balance check.
pub fn root_claim(
    ctx: &Ctx,
    root: B256,
    wallet: Address,
    nonce: u64,
) -> impl std::future::Future<Output = GatewayResult<Manifest>> + Send + 'static + use<> {
    root_claim_inline(ctx, root, wallet, nonce, Box::new(Vec::new))
}

pub type InlineSnapshot = Box<dyn FnOnce() -> Vec<Variant> + Send>;

/// Only public results already available to the writer become part of the root.
pub fn root_claim_inline(
    ctx: &Ctx,
    root: B256,
    wallet: Address,
    nonce: u64,
    snapshot: InlineSnapshot,
) -> impl std::future::Future<Output = GatewayResult<Manifest>> + Send + 'static + use<> {
    let proof = TRADE.try_with(Clone::clone).ok();
    let ctx = ctx.clone();
    async move {
        let proof = proof.ok_or_else(|| {
            ctx.err(
                ErrorCode::NotConfigured,
                "signed swap variants: no bound trade or parsing context",
            )
        })?;
        TRADE
            .scope(proof, async {
                let queue = ctx.wallet()?.queue_key;
                prepare(
                    &ctx,
                    root,
                    wallet,
                    nonce,
                    Some(queue),
                    vec![],
                    Some(snapshot),
                )
                .await
            })
            .await
    }
}

/// Claim the nonce and every already signed alternative in the same durable commit.
pub async fn begin_reserved_with(
    ctx: &Ctx,
    root: B256,
    wallet: Address,
    nonce: u64,
    signed: Vec<Variant>,
) -> GatewayResult<Manifest> {
    let queue = ctx.wallet()?.queue_key;
    prepare(ctx, root, wallet, nonce, Some(queue), signed, None).await
}

#[allow(clippy::too_many_arguments)]
async fn prepare(
    ctx: &Ctx,
    root: B256,
    wallet: Address,
    nonce: u64,
    queue: Option<String>,
    signed: Vec<Variant>,
    inline: Option<InlineSnapshot>,
) -> GatewayResult<Manifest> {
    let chain_id = ctx
        .chain_id()
        .ok_or_else(|| ctx.err(ErrorCode::NotConfigured, "missing chain id"))?;
    let venue = ctx.venue().0;
    let id = key(chain_id, &venue, root);
    let mut proof = TRADE.try_with(Clone::clone).map_err(|_| {
        ctx.err(
            ErrorCode::NotConfigured,
            "signed swap variants: no bound trade or parsing context",
        )
    })?;
    if proof.parse.wallet != Some(wallet)
        || proof.request.deal_id.is_empty()
        || proof.request.venue != ctx.venue()
    {
        return Err(ctx.err(
            ErrorCode::NotConfigured,
            "signed swap variants: deal or wallet mismatch",
        ));
    }
    proof.account.clone_from(&ctx.account);
    proof.parse.chain = Some(chain_tx::chain_tx(
        root,
        nonce,
        vec![],
        SendMethod::Bundle,
        &Tracked::bare(TxOutcome::Pending, None),
        None,
    ));
    let owner = format!("{chain_id}/{wallet:#x}/{nonce}");
    let proof_body =
        serde_json::to_string(&proof).map_err(|e| ctx.err(ErrorCode::Internal, e.to_string()))?;
    let claim = ctx
        .journal
        .db()
        .wallet()
        .write(move |c| {
            claim_swap(
                c,
                &id,
                &owner,
                Manifest {
                    queue_key: queue,
                    ..Manifest::empty(root, wallet, nonce, chain_id)
                },
                proof_body,
                &venue,
                signed,
                inline,
            )
        })
        .await
        .map_err(|e| ctx.err(ErrorCode::OutcomeUnknown, format!("swap manifest: {e}")))?;
    match claim {
        Claim::New(m) => Ok(m),
        Claim::Repeat => Err(ctx.err(
            ErrorCode::OutcomeUnknown,
            format!("swap {root:#x} already registered, reconcile its receipt"),
        )),
        Claim::Other(prior) => Err(ctx.err(
            ErrorCode::NonceConflict,
            format!("chain {chain_id} wallet {wallet:#x} nonce {nonce} already belongs to {prior}"),
        )),
    }
}

pub(super) enum Claim {
    New(Manifest),
    Repeat,
    Other(String),
}

#[allow(clippy::too_many_arguments)]
fn claim_swap(
    c: &mut Connection,
    id: &str,
    owner: &str,
    m: Manifest,
    proof: String,
    venue: &str,
    signed: Vec<Variant>,
    inline: Option<InlineSnapshot>,
) -> rusqlite::Result<Claim> {
    let tx = c.transaction()?;
    let result = claim_in(&tx, id, owner, m, proof, venue, signed, inline)?;
    if matches!(result, Claim::New(_)) {
        tx.commit()?;
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn claim_in(
    tx: &Connection, id: &str, owner: &str, mut m: Manifest, proof: String,
    venue: &str, signed: Vec<Variant>, inline: Option<InlineSnapshot>,
) -> rusqlite::Result<Claim> {
    if let Some(old) = body(tx, KIND, id)?.map(decode).transpose()? {
        let rejected = body(tx, REJECTED, id)?;
        if rejected.as_deref() != Some(old.generation.to_string().as_str()) {
            return Ok(
                if (old.root, old.wallet, old.nonce, old.chain_id)
                    == (m.root, m.wallet, m.nonce, m.chain_id)
                    && body(tx, PROOF, id)?.as_deref() == Some(proof.as_str())
                {
                    Claim::Repeat
                } else {
                    Claim::Other(id.to_owned())
                },
            );
        }
        m.generation = old
            .generation
            .checked_add(1)
            .ok_or(rusqlite::Error::InvalidQuery)?;
    }
    if body(tx, super::preintent::KIND, owner)?.is_some() {
        return Ok(Claim::Other(format!("precommitted direct swap {owner}")));
    }
    if let Some(prior) = body(tx, OWNER, owner)? {
        return Ok(Claim::Other(prior));
    }
    if let Some(queue) = m.queue_key.as_deref()
        && let Some(prior) = super::queue::reserve(tx, queue, m.root, m.nonce)?
    {
        return Ok(Claim::Other(prior));
    }
    for v in signed {
        link(tx, id, venue, &mut m, v)?;
    }
    write(tx, PROOF, id, proof)?;
    write(tx, OWNER, owner, format!("{id}@{}", m.generation))?;
    if let Some(snapshot) = inline {
        for variant in snapshot() {
            if compatible(&m, &variant) {
                m.remember(variant);
                m.inline_pending = true;
            }
        }
    }
    write(tx, KIND, id, encode(&m)?)?;
    Ok(Claim::New(m))
}

pub async fn owner_root(ctx: &Ctx, wallet: Address, nonce: u64) -> GatewayResult<Option<B256>> {
    let chain = ctx
        .chain_id()
        .ok_or_else(|| ctx.err(ErrorCode::NotConfigured, "missing chain id"))?;
    let owner = format!("{chain}/{wallet:#x}/{nonce}");
    ctx.journal
        .db()
        .wallet()
        .read(move |c| {
            let Some(prior) = body(c, OWNER, &owner)? else {
                return Ok(None);
            };
            let (key, _) = prior
                .rsplit_once('@')
                .ok_or(rusqlite::Error::InvalidQuery)?;
            Ok(Some(
                decode(body(c, KIND, key)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?)?.root,
            ))
        })
        .await
        .map_err(|e| ctx.err(ErrorCode::OutcomeUnknown, format!("read nonce owner: {e}")))
}

fn compatible(m: &Manifest, v: &Variant) -> bool {
    !(v.hash == m.root
        || v.value.is_zero()
        || v.payee == Address::ZERO
        || v.executor == Address::ZERO
        || (v.direct_router
            && (!crate::venues::bsc_dex::exec::ur_tip::pinned_chain(m.chain_id)
                || m.wallet == v.payee
                || !crate::venues::bsc_dex::exec::ur_tip::pinned_router(v.executor)))
        || m.variants.iter().any(|old| {
            (old.channel == v.channel && old.hash != v.hash)
                || (old.hash == v.hash
                    && (old.executor, old.payee, old.value, old.direct_router)
                        != (v.executor, v.payee, v.value, v.direct_router))
        }))
}

fn link(
    c: &Connection,
    id: &str,
    venue: &str,
    m: &mut Manifest,
    v: Variant,
) -> rusqlite::Result<()> {
    let alias = key(m.chain_id, venue, v.hash);
    if !compatible(m, &v) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    // One prepared statement both checks ownership and records the alias.
    // SQLite reports zero changed rows when another root already owns it.
    let changed = c
        .prepare_cached(
            "INSERT INTO core_state(kind,id,body,updated_at)
         VALUES(?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now'))
         ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body
         WHERE core_state.body=excluded.body",
        )?
        .execute(params![ALIAS, alias, id])?;
    if changed != 1 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    m.remember(v);
    Ok(())
}

/// A delayed lane may reuse the committed bare hash only while the same generation owns the nonce.
/// A writer failure alone proves neither that the root is current nor that it already landed.
pub(in crate::venues::bsc_dex) async fn require_active(
    ctx: &Ctx,
    m: &Manifest,
) -> GatewayResult<()> {
    let id = key(m.chain_id, &ctx.venue().0, m.root);
    let claim = format!("{id}@{}", m.generation);
    let owner = format!("{}/{:#x}/{}", m.chain_id, m.wallet, m.nonce);
    let live=ctx.journal.db().wallet().read(move|c|{
        c.query_row("SELECT EXISTS(SELECT 1 FROM core_state WHERE kind=?1 AND id=?2 AND body=?3) AND NOT EXISTS(SELECT 1 FROM core_state WHERE kind=?4 AND id=?3)",params![OWNER,owner,claim,super::outcome::KIND],|r|r.get::<_,bool>(0))
    }).await;
    if matches!(live, Ok(true)) {
        return Ok(());
    }
    Err(ctx
        .err(
            ErrorCode::OutcomeUnknown,
            "delayed channel cannot confirm active swap nonce ownership",
        )
        .pending(crate::gateway::pending::PendingRef {
            venue_ref: Some(m.root.to_string()),
            nonce: Some(m.nonce),
            ..Default::default()
        }))
}

pub async fn append(ctx: &Ctx, manifest: &Manifest, v: &Variant) -> GatewayResult<()> {
    append_batch(ctx, manifest, std::slice::from_ref(v)).await
}

/// Publish signed siblings together. A conflict or I/O failure exposes none of the batch.
pub async fn append_batch(
    ctx: &Ctx,
    manifest: &Manifest,
    variants: &[Variant],
) -> GatewayResult<()> {
    if variants.is_empty() {
        return Ok(());
    }
    let venue = ctx.venue().0;
    let id = key(manifest.chain_id, &venue, manifest.root);
    let owner = format!(
        "{}/{:#x}/{}",
        manifest.chain_id, manifest.wallet, manifest.nonce
    );
    let generation = manifest.generation;
    let signed = variants.to_vec();
    ctx.journal
        .db()
        .wallet()
        .write(move |c| {
            let tx = c.transaction()?;
            let claim = format!("{id}@{generation}");
            if body(&tx, OWNER, &owner)?.as_deref() != Some(claim.as_str())
                || body(&tx, super::outcome::KIND, &claim)?.is_some()
            {
                return Err(rusqlite::Error::InvalidQuery);
            }
            let mut m = decode(body(&tx, KIND, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?)?;
            if m.generation != generation {
                return Err(rusqlite::Error::InvalidQuery);
            }
            for v in signed {
                link(&tx, &id, &venue, &mut m, v)?;
            }
            write(&tx, KIND, &id, encode(&m)?)?;
            tx.commit()
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("signed swap variant: {e}"),
            )
        })
}

#[path = "inline.rs"]
mod inline;

pub(super) use inline::index_inline;

pub async fn load(ctx: &Ctx, hash: B256) -> GatewayResult<Option<Manifest>> {
    let Some(chain) = ctx.chain_id() else {
        return Ok(None);
    };
    let venue = ctx.venue().0;
    ctx.journal
        .db()
        .wallet()
        .read(move |c| {
            let snapshot = c.transaction()?;
            let Some(root) = inline::reverse_root(&snapshot, chain, &venue, hash)? else {
                return Ok(None);
            };
            let Some(m) = body(&snapshot, KIND, &root)?.map(decode).transpose()? else {
                return Ok(None);
            };
            if body(&snapshot, REJECTED, &root)?.as_deref()
                == Some(m.generation.to_string().as_str())
            {
                return Ok(None);
            }
            if m.root != hash && !m.variants.iter().any(|v| v.hash == hash) {
                return Err(rusqlite::Error::InvalidQuery);
            }
            Ok(Some(m))
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("read signed swap variants: {e}"),
            )
        })
}

pub async fn proof(ctx: &Ctx, m: &Manifest) -> GatewayResult<TradeProof> {
    let id = key(m.chain_id, &ctx.venue().0, m.root);
    ctx.journal
        .db()
        .wallet()
        .read(move |c| {
            let entry = body(c, PROOF, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            serde_json::from_str(&entry).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("signed swap context: {e}"),
            )
        })
}

/// A definitive rejection of every posted signed transaction frees this nonce for a later deal.
/// The original proof stays immutable for inspection; a late call cannot remove another reservation.
pub async fn release_unsent(ctx: &Ctx, m: &Manifest) -> GatewayResult<()> {
    release_owned_unsent(ctx, m).await.map(|_| ())
}

/// Only a successful compare-and-delete of this generation authorizes an in-memory release.
pub async fn release_owned_unsent(ctx: &Ctx, m: &Manifest) -> GatewayResult<bool> {
    let owner = format!("{}/{:#x}/{}", m.chain_id, m.wallet, m.nonce);
    let id = key(m.chain_id, &ctx.venue().0, m.root);
    let generation = m.generation;
    let claim = format!("{id}@{generation}");
    ctx.journal.db().wallet().write(move|c|{
        let tx=c.transaction()?;
        if body(&tx,super::outcome::KIND,&claim)?.is_some() {return Err(rusqlite::Error::InvalidQuery);}
        let released=tx.execute("DELETE FROM core_state WHERE kind=?1 AND id=?2 AND body=?3",params![OWNER,owner,claim])?!=0;
        if released {
            let mut prior=decode(body(&tx,KIND,&id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?)?;
            if let Some(queue)=prior.queue_key.as_deref() {
                super::queue::release(&tx,queue,prior.root,prior.nonce)?;
            }
            for hash in prior.hashes() {
                let alias=id.rsplit_once('/').ok_or(rusqlite::Error::InvalidQuery)?.0;
                tx.execute("DELETE FROM core_state WHERE kind=?1 AND id=?2 AND body=?3",params![ALIAS,format!("{alias}/{hash:#x}"),id])?;
            }
            tx.execute("INSERT INTO core_state(kind,id,body,updated_at) SELECT kind||'_rejected',?1,body,updated_at FROM core_state WHERE kind IN (?2,?3) AND id=?4",params![claim,KIND,PROOF,id])?;
            if prior.inline_pending { prior.inline_pending=false; write(&tx,KIND,&id,encode(&prior)?)?; }
            write(&tx,REJECTED,&id,generation.to_string())?;
        }
        tx.commit()?;
        Ok(released)
    }).await.map_err(|e|ctx.err(ErrorCode::OutcomeUnknown,format!("release rejected swap nonce: {e}")))
}
