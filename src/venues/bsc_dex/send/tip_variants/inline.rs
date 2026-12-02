//! Recover newly signed hashes through the partial index until the final receipt promotes their aliases.
use super::{ALIAS, KIND, REJECTED, body, decode, encode, key, link, write};
use alloy_primitives::B256;
use rusqlite::{Connection, params};

const INLINE_ROOTS: &str = "SELECT id FROM core_state INDEXED BY channel_swap_inline_pending
    WHERE kind='channel_swap_manifest' AND json_valid(body) AND json_extract(body,'$.inline_pending')=1
    AND id>=?1 AND id<?2
    AND EXISTS (SELECT 1 FROM json_each(core_state.body,'$.variants') AS v
                WHERE json_extract(v.value,'$.hash')=?3) LIMIT 2";

pub(super) fn reverse_root(
    c: &Connection,
    chain: u64,
    venue: &str,
    hash: B256,
) -> rusqlite::Result<Option<String>> {
    let id = key(chain, venue, hash);
    let mut found = body(c, ALIAS, &id)?;
    let mut consider = |other: String| -> rusqlite::Result<()> {
        if found.as_ref().is_some_and(|saved| saved != &other) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        found = Some(other);
        Ok(())
    };
    if let Some(raw) = body(c, KIND, &id)? {
        let rejected = body(c, REJECTED, &id)?;
        if rejected.is_none()
            || rejected.as_deref() != Some(decode(raw)?.generation.to_string().as_str())
        {
            consider(id)?;
        }
    }
    let mut query = match c.prepare_cached(INLINE_ROOTS) {
        Ok(query) => query,
        Err(error) => {
            // Read-only tools may open an older ledger without running migrations.
            let present: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='channel_swap_inline_pending')", [], |row| row.get(0))?;
            if present {
                return Err(error);
            }
            return Ok(found);
        }
    };
    // '/' is followed by '0' in the SQLite BINARY collation.
    let mut rows = query.query(params![
        format!("{chain}/{venue}/"),
        format!("{chain}/{venue}0"),
        format!("{hash:#x}")
    ])?;
    while let Some(row) = rows.next()? {
        consider(row.get(0)?)?;
    }
    Ok(found)
}

/// Use the caller's final receipt transaction. Alias conflicts roll back both the index and the fact.
pub(in crate::venues::bsc_dex::send::tip_variants) fn index_inline(
    c: &Connection,
    id: &str,
    venue: &str,
    generation: u64,
) -> rusqlite::Result<()> {
    let mut m = decode(body(c, KIND, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?)?;
    if m.generation != generation {
        return Err(rusqlite::Error::InvalidQuery);
    }
    if !m.inline_pending {
        return Ok(());
    }
    for v in m.variants.clone() {
        if reverse_root(c, m.chain_id, venue, v.hash)?.as_deref() != Some(id) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        link(c, id, venue, &mut m, v)?;
    }
    m.inline_pending = false;
    write(c, KIND, id, encode(&m)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::Db;

    #[tokio::test]
    async fn search_uses_pending_index_within_exact_chain_and_venue() {
        let dir = std::env::temp_dir().join(format!(
            "arb-tip-lookup-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir(&dir).unwrap();
        let db = Db::open(&dir.join("bot.sqlite")).unwrap();
        db.ledger()
            .write(|conn| {
                let hash = B256::repeat_byte(41);
                let hash_text = format!("{hash:#x}");
                let raw =
                    serde_json::json!({"inline_pending":true,"variants":[{"hash":hash_text}]})
                        .to_string();
                for id in ["56/bsc_dex_alt/other", "8453/bsc_dex/other"] {
                    write(conn, KIND, id, raw.clone())?;
                }
                assert!(reverse_root(conn, 56, "bsc_dex", hash)?.is_none());
                let plan = format!("EXPLAIN QUERY PLAN {INLINE_ROOTS}");
                let mut stmt = conn.prepare(&plan)?;
                let details = stmt
                    .query_map(params!["56/bsc_dex/", "56/bsc_dex0", hash_text], |row| {
                        row.get::<_, String>(3)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                assert!(
                    details.iter().any(|line| line.contains("SEARCH")
                        && line.contains("channel_swap_inline_pending")
                        && line.contains("id>")),
                    "{details:?}"
                );
                Ok(())
            })
            .await
            .unwrap();
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
