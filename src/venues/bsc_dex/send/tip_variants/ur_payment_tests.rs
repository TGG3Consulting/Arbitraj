use super::*;

fn beldex() -> Receipt {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/bsc_ur_tip/beldex-receipt.json"
    )))
    .unwrap()
}

#[test]
fn direct_tip_is_bound_to_the_exact_signed_bsc_transaction() {
    // The recorded BELDEX root used no payment. A distinct simulated receipt below
    // exercises the accounting of a hash registered by the router variant signer.
    let bare = beldex();
    let root = bare.transaction_hash.unwrap();
    let mut manifest = Manifest::empty(root, bare.from.unwrap(), 17, 56);
    let signed = B256::repeat_byte(19);
    let v = Variant {
        hash: signed,
        channel: "club48".into(),
        executor: bare.to.unwrap(),
        direct_router: true,
        payee: Address::repeat_byte(4),
        value: U256::from(1_000_000_000_000_000u64),
        planned_cost_usdt: None,
    };
    manifest.remember(v);
    let saved = serde_json::to_string(&manifest).unwrap();
    let mut restored: Manifest = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.payment(&bare).unwrap(), (root, None));

    let mut winner = bare.clone();
    winner.transaction_hash = Some(signed);
    winner.logs.clear(); // A native TRANSFER by this router emits no payment event.
    assert_eq!(
        restored.payment(&winner).unwrap(),
        (signed, Some(rust_decimal::Decimal::new(1, 3)))
    );
    winner.status = U64::ZERO;
    assert_eq!(restored.payment(&winner).unwrap(), (signed, None));

    winner.status = U64::from(1);
    winner.to = None;
    assert!(restored.payment(&winner).is_err());
    winner.to = bare.to;
    winner.from = None;
    assert!(restored.payment(&winner).is_err());
    winner.from = bare.from;
    restored.chain_id = 8453;
    assert!(restored.payment(&winner).is_err());
    restored.chain_id = 56;
    winner.transaction_hash = Some(B256::repeat_byte(20));
    assert!(restored.payment(&winner).is_err());
    winner.transaction_hash = Some(signed);

    // Old manifests without the new field still require the executor payment event.
    let mut old = serde_json::to_value(&restored).unwrap();
    old["variants"][0]
        .as_object_mut()
        .unwrap()
        .remove("direct_router");
    let historical: Manifest = serde_json::from_value(old).unwrap();
    assert!(historical.payment(&winner).is_err());

    let foreign = Address::repeat_byte(8);
    restored.variants[0].executor = foreign;
    winner.to = Some(foreign);
    assert!(restored.payment(&winner).is_err());
}

#[test]
fn nested_bloxroute_payment_requires_one_forwarder_event_for_the_final_payee() {
    use crate::venues::bsc_dex::exec::{atomic_tip::BLOXROUTE, ur_tip::FORWARDER};

    let bare = beldex();
    let root = bare.transaction_hash.unwrap();
    let mut manifest = Manifest::empty(root, bare.from.unwrap(), 17, 56);
    let hash = B256::repeat_byte(20);
    manifest.remember(Variant {
        hash,
        channel: "bloxroute_cloud".into(),
        executor: bare.to.unwrap(),
        direct_router: true,
        payee: BLOXROUTE,
        value: U256::from(12345),
        planned_cost_usdt: None,
    });
    // Recovery starts with the durable commitment, independent of current channel settings.
    let mut recovered: Manifest =
        serde_json::from_slice(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    let mut r = bare.clone();
    r.transaction_hash = Some(hash);
    let mut event = serde_json::to_value(&r.logs[0]).unwrap();
    r.logs.clear();
    let set_event = |r: &mut Receipt, value: &serde_json::Value| {
        r.logs = vec![serde_json::from_value(value.clone()).unwrap()]
    };
    assert!(recovered.payment(&r).is_err());
    event["address"] = serde_json::json!(FORWARDER);
    event["topics"] = serde_json::json!([
        keccak256(b"ChannelTipPaid(address,uint256)"),
        BLOXROUTE.into_word()
    ]);
    event["data"] = serde_json::json!(format!("0x{:064x}", 12345u64));
    set_event(&mut r, &event);
    assert_eq!(
        recovered.payment(&r).unwrap(),
        (hash, Some(rust_decimal::Decimal::new(12345, 18)))
    );
    r.logs.push(r.logs[0].clone());
    assert!(recovered.payment(&r).is_err());
    let mut wrong = event.clone();
    wrong["address"] = serde_json::json!(r.to.unwrap());
    set_event(&mut r, &wrong);
    assert!(recovered.payment(&r).is_err());
    wrong = event.clone();
    wrong["topics"][1] = serde_json::json!(FORWARDER.into_word());
    set_event(&mut r, &wrong);
    assert!(recovered.payment(&r).is_err());
    wrong = event.clone();
    wrong["data"] = serde_json::json!(format!("0x{:064x}", 12344u64));
    set_event(&mut r, &wrong);
    assert!(recovered.payment(&r).is_err());
    set_event(&mut r, &event);
    recovered.variants[0].channel = "club48".into();
    assert!(recovered.payment(&r).is_err());
    recovered.variants[0].channel = "bloxroute_cloud".into();
    r.status = U64::ZERO;
    assert_eq!(recovered.payment(&r).unwrap(), (hash, None));
    assert_eq!(recovered.payment(&bare).unwrap(), (root, None));
}
