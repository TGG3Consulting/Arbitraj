use super::*;
#[test]
fn recorded_bloxroute_transfer_survives_restart_and_posts_once() {
    let data: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/data/bsc_fixed_tip_receipt.json"
    ))
    .unwrap();
    let t: Transfer = serde_json::from_value(data["transaction"].clone()).unwrap();
    let mut r: receipt::Receipt = serde_json::from_value(data["receipt"].clone()).unwrap();
    let i = Intent {
        link: Link {
            deal: "fixed".into(),
            asset: Asset {
                chain: None,
                ticker: "TOKEN".into(),
                contract: None,
            },
            venue: VenueId("bsc_dex".into()),
        },
        account: Some("w".into()),
        start_block: 0,
        swap: B256::repeat_byte(4),
        chain: 56,
        hash: t.hash,
        wallet: t.from,
        nonce: t.nonce.to(),
        recipient: t.to.unwrap(),
        value: t.value,
    };
    let f = confirmed(&i, &t, &r).unwrap();
    assert_eq!(f.tip, Decimal::new(6, 6));
    assert_eq!(
        f.gas,
        num::to_decimal(U256::from(57_242u64) * r.effective_gas_price, 18).unwrap()
    );
    let mut other = i.clone();
    other.nonce += 1;
    assert!(confirmed(&other, &t, &r).is_none());
    other = i.clone();
    other.recipient = Address::ZERO;
    assert!(confirmed(&other, &t, &r).is_none());
    r.status = U64::ZERO;
    let reverted = confirmed(&i, &t, &r).unwrap();
    assert_eq!(reverted.tip, Decimal::ZERO);
    assert_eq!(reverted.gas, f.gas);
    let file = std::env::temp_dir().join(format!(
        "arb-fixed-tip-{}-{}.sqlite",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let mut c = rusqlite::Connection::open(&file).unwrap();
    c.execute_batch("CREATE TABLE core_state(kind TEXT,id TEXT,body TEXT,updated_at TEXT,PRIMARY KEY(kind,id));").unwrap();
    register(&mut c, &i).unwrap();
    drop(c);
    let mut c = rusqlite::Connection::open(&file).unwrap();
    publish(&mut c, &i, &f).unwrap();
    publish(&mut c, &i, &f).unwrap();
    register(&mut c, &i).unwrap();
    assert!(register(&mut c, &other).is_err());
    for (kind, count) in [(WAIT, 0), (PENDING, 1), (CONFIRMED, 1)] {
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM core_state WHERE kind=?1",
                [kind],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            count
        );
    }
    drop(c);
    std::fs::remove_file(file).unwrap();
}
