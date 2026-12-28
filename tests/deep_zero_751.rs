mod deod_661_common;
mod wkc_751;
use arb::core::stuck_reason::StuckReason;
use deod_661_common::*;
use wkc_751::*;

/// О2: вложено 0 — как до 751: самого полного стакана автомат не берёт и продаёт видимую часть сам, часть за частью.
#[test]
fn nothing_invested_sells_the_seen_part_as_before() {
    big(async {
        let s = wkc("zero", 20, &[1000]).await;
        let mut x = wkc_deal("751-ZERO");
        (x.invested, x.spent, x.buy) = (d("0"), d("0"), None);
        arb::core::ledger::save(&s.core, &x).await;
        arb::core::stuck::handle_as_is(&s.core, x, StuckReason::Unprofitable).await;
        let (o, t) = (s.orders(), s.lines("751-ZERO"));
        assert!(!o.is_empty(), "{t:#?}");
        assert_eq!((o[0].0, o[0].1, o[0].2), (false, d("9607958943"), d("0.00000004665")), "{t:#?}");
        assert!(s.bingx.0.deep.asked().is_empty(), "{t:#?}");
    });
}
