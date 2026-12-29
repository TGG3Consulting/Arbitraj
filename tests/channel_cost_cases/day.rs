use super::*;
use crate::core::{
    channel_cost_recovery::Charge,
    daily,
    deal::{Deal, Step},
    test_core,
    types::{Asset, Direction, VenueId},
};
use alloy_primitives::B256;
use futures_util::FutureExt;
fn card(id: &str) -> Deal {
    let mut d = Deal::new(
        id.into(),
        Direction {
            asset: Asset {
                chain: None,
                contract: None,
                ticker: "GAIB".into(),
            },
            buy_on: VenueId("mexc".into()),
            sell_on: VenueId("bsc_dex".into()),
            buy_cash: crate::core::types::Cash::Base,
            sell_cash: crate::core::types::Cash::Base,
        },
        serde_json::Value::Null,
        Decimal::ONE,
    );
    d.step = Step::Closed;
    d
}
fn receipt(d: &Deal) -> Posting {
    Posting {
        receipt: Charge {
            deal: d.id.clone(),
            venue: d.direction.sell_on.clone(),
            asset: d.direction.asset.clone(),
            account: None,
            hash: B256::repeat_byte(17),
            gas: Decimal::ONE,
            tip: Decimal::ONE,
            rate: Decimal::ONE,
            separate: false,
        },
        gas_usdt: Decimal::ONE,
        tip_usdt: Decimal::ONE,
        baseline: None,
        provisional: None,
        day: chrono::Utc::now().date_naive(),
        booked_day: true,
    }
}
#[tokio::test]
async fn another_trade_and_late_receipt_keep_both_totals_in_both_orders() {
    for first_receipt in [true, false] {
        let dir = std::env::temp_dir().join(format!(
            "arb-tip-day-{}-{}-{first_receipt}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let core = test_core::open(&dir).await;
        let d = card("original");
        lk(&core.inner.deals).insert(d.id.clone(), d.clone());
        let mut other = card("another");
        let lock = core.inner.channel_day.write().await;
        let mut paid = Box::pin(post(&core, "receipt".into(), receipt(&d)));
        let mut sold = Box::pin(daily::settle(&core, &mut other, Decimal::from(11)));
        if first_receipt {
            assert!(paid.as_mut().now_or_never().is_none());
            assert!(sold.as_mut().now_or_never().is_none());
        } else {
            assert!(sold.as_mut().now_or_never().is_none());
            assert!(paid.as_mut().now_or_never().is_none());
        }
        drop(lock);
        tokio::join!(paid, sold);
        assert_eq!(lk(&core.inner.risk).day.final_usd, Decimal::from(9));
        post(&core, "receipt".into(), receipt(&d)).await;
        assert_eq!(lk(&core.inner.risk).day.final_usd, Decimal::from(9));
        // Simulate a failed ledger save after the first in-memory daily posting. The
        // next unrelated successful daily snapshot includes that receipt and acknowledges it.
        core.inner.deps.db.ledger().write(|db|db.execute("INSERT OR REPLACE INTO core_state (kind,id,body,updated_at) VALUES('channel_cost_day_pending','receipt','{}','now')",[]).map(|_|())).await.unwrap();
        let mut next = card("next");
        daily::settle(&core, &mut next, Decimal::ZERO).await;
        let waiting=core.inner.deps.db.ledger().read(|db|db.query_row("SELECT COUNT(*) FROM core_state WHERE kind='channel_cost_day_pending' AND id='receipt'",[],|r|r.get::<_,i64>(0))).await.unwrap();
        assert_eq!(waiting, 0);
        let stored = core
            .inner
            .deps
            .db
            .ledger()
            .read(|c| {
                c.query_row(
                    "SELECT body FROM daily_result ORDER BY day DESC LIMIT 1",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .await
            .unwrap();
        let persisted: Book = serde_json::from_str(&stored).unwrap();
        assert_eq!(persisted.final_usd, Decimal::from(9));
        assert_eq!(
            persisted.pair_final.values().sum::<Decimal>(),
            Decimal::from(9)
        );
    }
}
#[test]
fn yesterdays_provisional_and_todays_fee_settle_to_the_full_fact_once() {
    let today = chrono::Utc::now().date_naive();
    let yesterday = today.pred_opt().unwrap();
    let mut b = Book::default();
    b.provisional
        .insert("original".into(), (Decimal::from(-10), yesterday));
    let fee = DayCost {
        pair: "p".into(),
        deal: "original".into(),
        delta: Decimal::from(-2),
        prior: Some(Decimal::from(-10)),
    };
    apply(&mut b, "receipt", &fee, today);
    apply(&mut b, "receipt", &fee, today);
    assert_eq!(b.final_usd, Decimal::from(-2));
    let (revised, _) = b.provisional.remove("original").unwrap();
    assert_eq!(revised, Decimal::from(-12));
    let eventual = Decimal::from(5);
    assert_eq!(
        Decimal::from(-10) + b.final_usd + eventual - revised,
        eventual
    );
}
