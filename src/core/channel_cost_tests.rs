use super::*;
use crate::core::{
    channel_cost_recovery::{Charge, charged},
    deal::Step,
    types::{Asset, DexAccountId, Direction, VenueId},
};
use alloy_primitives::B256;
use rust_decimal::Decimal;
fn fixture() -> (rusqlite::Connection, Deal, Charge) {
    let c = rusqlite::Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE core_state(kind TEXT, id TEXT,body TEXT,updated_at TEXT,PRIMARY KEY(kind,id));").unwrap();
    let venue = VenueId("bsc_dex".into());
    let asset = Asset {
        ticker: "GAIB".into(),
        contract: None,
        chain: None,
    };
    let mut d = Deal::new(
        "receipt-projection".into(),
        Direction {
            asset: asset.clone(),
            buy_on: venue.clone(),
            sell_on: VenueId("mexc".into()),
        },
        serde_json::Value::Null,
        Decimal::ONE,
    );
    d.step = Step::Closed;
    d.result_usd = Some(Decimal::from(50));
    d.dex_account = Some(DexAccountId("w2".into()));
    let charge = Charge {
        deal: d.id.clone(),
        venue,
        asset,
        account: Some("w2".into()),
        hash: B256::repeat_byte(77),
        gas: Decimal::ONE,
        tip: Decimal::from(2),
        rate: Decimal::from(3),
        separate: true,
    };
    (c, d, charge)
}
fn put(c: &rusqlite::Connection, kind: &str, id: &str, body: String) {
    c.execute(
        "INSERT OR REPLACE INTO core_state VALUES(?1,?2,?3,'now')",
        params![kind, id, body],
    )
    .unwrap();
}
#[test]
fn partial_regular_and_recovered_receipt_commute_in_both_sql_orders() {
    for late in [false, true] {
        let (mut c, mut d, charge) = fixture();
        let id = d.id.clone();
        let initial = d.clone();
        d.spent = Decimal::from(3);
        d.result_usd = Some(Decimal::from(47));
        charged(&mut d, charge.hash, true, charge.gas);
        put(
            &c,
            ledger::KIND,
            &id,
            encode(if late { &initial } else { &d }).unwrap(),
        );
        put(&c, PENDING, "receipt", encode(&charge).unwrap());
        apply(&mut c, "receipt").unwrap().unwrap();
        if late {
            let body = protect(&c, ledger::KIND, &id, encode(&d).unwrap()).unwrap();
            put(&c, ledger::KIND, &id, body);
        }
        let result = saved(&c, &id).unwrap().unwrap();
        assert_eq!(result.spent, Decimal::from(9));
        assert_eq!(result.result_usd, Some(Decimal::from(41)));
        c.execute(
            "DELETE FROM core_state WHERE kind='channel_cost_day_pending'",
            [],
        )
        .unwrap();
        put(&c, PENDING, "receipt", encode(&charge).unwrap());
        apply(&mut c, "receipt").unwrap();
        assert_eq!(
            c.query_row(
                "SELECT COUNT(*) FROM core_state WHERE kind='channel_cost_day_pending'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        let after = saved(&c, &id).unwrap().unwrap();
        assert_eq!(after.spent, result.spent);
        assert_eq!(after.day_book.len(), 1);
        assert!(apply(&mut c, "receipt").unwrap().is_none());
    }
}
#[test]
fn foreign_wallet_network_or_venue_and_unfinished_cards_stay_pending() {
    let (mut c, d, charge) = fixture();
    put(&c, ledger::KIND, &d.id, encode(&d).unwrap());
    for mut z in [charge.clone(), charge.clone(), charge.clone()]
        .into_iter()
        .enumerate()
    {
        match z.0 {
            0 => z.1.account = Some("w3".into()),
            1 => z.1.asset.chain = Some(crate::core::types::ChainId("base".into())),
            _ => z.1.venue = VenueId("base_dex".into()),
        }
        put(&c, PENDING, "receipt", encode(&z.1).unwrap());
        assert!(apply(&mut c, "receipt").unwrap().is_none());
    }
    let mut open = d.clone();
    open.step = Step::Buying;
    put(&c, ledger::KIND, &d.id, encode(&open).unwrap());
    put(&c, PENDING, "receipt", encode(&charge).unwrap());
    assert!(apply(&mut c, "receipt").unwrap().is_none());
    open.step = Step::Halted;
    open.note(crate::core::ledger_load::INTERRUPTED);
    open.result_usd = None;
    open.provisional_usd = Some(Decimal::from(-3));
    put(&c, ledger::KIND, &d.id, encode(&open).unwrap());
    let fixed = apply(&mut c, "receipt").unwrap().unwrap();
    assert_eq!(fixed.provisional_usd, Some(Decimal::from(-12)));
    assert_eq!(fixed.result_usd, None);
}
