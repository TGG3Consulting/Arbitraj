//! Persist the existing wallet queue and the signed-variant manifest under the same SQLite transaction.
//! A previous reservation belongs to its current operation until its outcome is resolved.
use crate::core::types::WalletQueueState;
use alloy_primitives::B256;
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};

fn read(c: &Connection, key: &str) -> rusqlite::Result<Option<WalletQueueState>> {
    let data: Option<String> = c
        .query_row("SELECT body FROM wallet_queue WHERE venue=?1", [key], |r| {
            r.get(0)
        })
        .optional()?;
    data.map(|s| {
        serde_json::from_str(&s).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })
    })
    .transpose()
}

fn write(c: &Connection, key: &str, state: &WalletQueueState) -> rusqlite::Result<()> {
    let data = serde_json::to_string(state)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    c.execute("INSERT INTO wallet_queue (venue,body,updated_at) VALUES (?1,?2,?3) ON CONFLICT(venue) DO UPDATE SET body=excluded.body,updated_at=excluded.updated_at",params![key,data,Utc::now().to_rfc3339()])?;
    Ok(())
}

pub(super) fn reserve(
    c: &Connection,
    key: &str,
    root: B256,
    nonce: u64,
) -> rusqlite::Result<Option<String>> {
    match read(c, key)? {
        None | Some(WalletQueueState::Free) => {}
        Some(WalletQueueState::Busy { nonce, hash, .. }) => {
            return Ok(Some(format!(
                "wallet queue {key}, nonce {nonce}, tx {hash:#x}"
            )));
        }
        Some(WalletQueueState::Halted {
            nonce: n, hash: h, ..
        }) if n == Some(nonce) && h == Some(root) => {}
        Some(WalletQueueState::Halted { nonce, hash, .. }) => {
            return Ok(Some(format!(
                "wallet queue {key}, nonce {nonce:?}, tx {hash:?}"
            )));
        }
    }
    write(
        c,
        key,
        &WalletQueueState::Halted {
            reason: "Ожидается подтверждение подписанного свопа".into(),
            nonce: Some(nonce),
            hash: Some(root),
            since: Utc::now(),
        },
    )?;
    Ok(None)
}

pub(super) fn release(c: &Connection, key: &str, root: B256, nonce: u64) -> rusqlite::Result<()> {
    if matches!(read(c,key)?,Some(WalletQueueState::Halted{nonce:Some(n),hash:Some(h),..}) if n==nonce&&h==root)
    {
        write(c, key, &WalletQueueState::Free)?;
    }
    Ok(())
}
