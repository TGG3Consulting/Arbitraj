//! On restart, find the wallet's actual signed variant before allowing the queue to advance.
//! Normal resolution validates the route, records the winning swap/cancellation fee once, and releases the matching root.
use super::super::{
    node::rpc,
    parts::Parts,
    resolve,
    send::tip_variants::{self, Manifest},
};
use crate::gateway::{errors::ErrorCode, pending::PendingRef};
use alloy_primitives::{Address, B256};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mined {
    transaction_hash: B256,
    from: Address,
}

pub(super) async fn recover(p: &Parts, m: &Manifest, from: Address, nonce: u64) -> bool {
    if (m.wallet, m.nonce) != (from, nonce) {
        return false;
    }
    let Ok(proof) = tip_variants::proof(&p.ctx, m).await else {
        return false;
    };
    let Ok(cancels) = tip_variants::cancels(&p.ctx, m).await else {
        return false;
    };
    let mut hashes = m.hashes();
    hashes.extend(cancels);
    for hash in hashes {
        match rpc::call::<Option<Mined>>(&p.ctx, "eth_getTransactionReceipt", json!([hash])).await {
            Ok(None) => continue,
            Ok(Some(r)) if r.transaction_hash == hash && r.from == from => {}
            _ => return false,
        }
        let pending = PendingRef {
            nonce: Some(nonce),
            venue_ref: Some(m.root.to_string()),
            ..Default::default()
        };
        let outcome = resolve::trade(p, proof.request, &pending).await;
        return matches!(outcome, Ok(Some(_)))
            || matches!(outcome,Err(ref e) if matches!(e.code,ErrorCode::SwapReverted|ErrorCode::TxNotIncluded));
    }
    false
}
