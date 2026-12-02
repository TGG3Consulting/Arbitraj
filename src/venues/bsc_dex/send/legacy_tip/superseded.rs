//! Close an unresolved fixed payment only on evidence that another canonical
//! transaction spent the same account nonce. One background search per pass.
use super::*;

#[derive(Deserialize, Serialize)]
pub(super) struct Evidence {
    hash: B256,
    block: B256,
    height: u64,
    index: U64,
}

#[derive(Deserialize)]
struct Other {
    hash: B256,
    from: Address,
    nonce: U64,
}
#[derive(Deserialize)]
struct Block {
    number: U64,
    hash: B256,
    transactions: Vec<Other>,
}

async fn count(ctx: &Ctx, w: Address, block: u64) -> GatewayResult<u64> {
    rpc::call::<U64>(
        ctx,
        "eth_getTransactionCount",
        json!([w, format!("{block:#x}")]),
    )
    .await
    .map(|n| n.to())
}
fn competing(i: &Intent, b: &Block) -> Option<Evidence> {
    let (position, t) = b
        .transactions
        .iter()
        .enumerate()
        .find(|(_, t)| t.from == i.wallet && t.nonce == U64::from(i.nonce))?;
    (t.hash != i.hash).then_some(Evidence {
        hash: t.hash,
        block: b.hash,
        height: b.number.to(),
        index: U64::try_from(position).ok()?,
    })
}
fn close(c: &mut rusqlite::Connection, i: &Intent, e: &Evidence) -> rusqlite::Result<()> {
    let tx = c.transaction()?;
    let id = key(i);
    let raw: Option<String> = tx
        .query_row(
            "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
            params![WAIT, id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(()) };
    if decode::<Intent>(&raw)? != *i {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.execute(
        "INSERT INTO core_state(kind,id,body,updated_at) VALUES(?1,?2,?3,?4)",
        params![
            SUPERSEDED,
            id,
            encode(&(i, e))?,
            chrono::Utc::now().to_rfc3339()
        ],
    )?;
    tx.execute(
        "DELETE FROM core_state WHERE kind=?1 AND id=?2",
        params![WAIT, id],
    )?;
    tx.commit()
}
pub(super) async fn reconcile(ctx: &Ctx, i: &Intent) -> GatewayResult<()> {
    let depth = ctx.int("send.deposit_confirmations")?;
    let head = rpc::call::<U64>(ctx, "eth_blockNumber", json!([]))
        .await?
        .to::<u64>();
    let Some(mut high) = head.checked_sub(depth).filter(|h| *h >= i.start_block) else {
        return Ok(());
    };
    if count(ctx, i.wallet, high).await? <= i.nonce {
        return Ok(());
    }
    let mut low = i.start_block;
    // A missing/pruned historical state leaves the original intent outstanding.
    while low < high {
        let mid = low + (high - low) / 2;
        if count(ctx, i.wallet, mid).await? > i.nonce {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    let b = rpc::call::<Block>(
        ctx,
        "eth_getBlockByNumber",
        json!([format!("{low:#x}"), true]),
    )
    .await?;
    let Some(e) = competing(i, &b).filter(|e| e.height == low) else {
        return Ok(());
    };
    let Some(r) = receipt::read(ctx, e.hash).await? else {
        return Ok(());
    };
    if r.transaction_hash != Some(e.hash)
        || r.block_hash != Some(e.block)
        || r.block_number != U64::from(e.height)
        || r.transaction_index != Some(e.index)
    {
        return Ok(());
    }
    canonical_receipt::verify(ctx, e.hash, &r).await?;
    let i = i.clone();
    ctx.journal
        .db()
        .ledger()
        .write(move |c| close(c, &i, &e))
        .await
        .map_err(|err| db_err(ctx, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonce_growth_without_matching_canonical_transaction_does_not_close() {
        let f: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/data/bsc_fixed_tip_receipt.json"
        ))
        .unwrap();
        let t: Transfer = serde_json::from_value(f["transaction"].clone()).unwrap();
        let mut i = Intent {
            link: Link {
                deal: "legacy".into(),
                venue: VenueId("bsc_dex".into()),
                asset: Asset {
                    chain: None,
                    ticker: "T".into(),
                    contract: None,
                },
            },
            chain: 56,
            account: None,
            swap: B256::ZERO,
            hash: t.hash,
            start_block: 0,
            wallet: t.from,
            nonce: t.nonce.to(),
            recipient: t.to.unwrap(),
            value: t.value,
        };
        let b = Block {
            number: t.block_number.unwrap(),
            hash: t.block_hash.unwrap(),
            transactions: vec![Other {
                hash: t.hash,
                from: t.from,
                nonce: t.nonce,
            }],
        };
        assert!(competing(&i, &b).is_none());
        i.hash = B256::repeat_byte(7);
        i.nonce += 1;
        assert!(competing(&i, &b).is_none());
        i.nonce -= 1;
        let e = competing(&i, &b).unwrap();
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE core_state(kind TEXT,id TEXT,body TEXT,updated_at TEXT,PRIMARY KEY(kind,id));").unwrap();
        register(&mut c, &i).unwrap();
        close(&mut c, &i, &e).unwrap();
        close(&mut c, &i, &e).unwrap();
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM core_state WHERE kind=?1",
                [SUPERSEDED],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM core_state WHERE kind=?1 OR kind=?2",
                params![WAIT, PENDING],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}
