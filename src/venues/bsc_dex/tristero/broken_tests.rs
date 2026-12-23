//! В8 критики 23.12.2026: запись ордера, которая не читается, держит монету, а не пропускается. Файл учёта настоящий,
//! ордер — записанный (fills_tests.rs), порча — правкой строки в базе.
use super::{
    fills_tests::fills,
    prior::{complete, pending, prior, spare},
    prior_tests::{DEAL, marker, open, record, request},
};
use crate::{
    core::types::{Asset, TradeRequest},
    gateway::errors::ErrorCode,
    venues::bsc_dex::hashflow::recovery_tests::directory,
};
use rust_decimal::Decimal;

/// В8: испорченная запись ордера не снимает защиту — ни продажи этой сделки, ни продажи и вывода монеты другими.
#[tokio::test]
async fn unreadable_record_keeps_holding_the_coin() {
    let coin = fills()[0].order.q.src;
    // Без поля deadline монета записи известна; испорченный текст — не известно ничего.
    for (damage, other_coin_sells) in [("json_remove(body,'$.lookup.parse.tristero.order.q.deadline')", true), ("'{'", false)] {
        let dir = directory("tristero-broken", 42161);
        {
            let p = open(&dir).await;
            let r = request(&p, 5);
            let m = marker(&p, &r, 300);
            record(&p, &r, &m).await;
            let sql = format!("UPDATE core_state SET body={damage} WHERE id=?1");
            p.ctx.journal.db().ledger().write(move |c| c.execute(&sql, [m.key])).await.unwrap();
        }
        let p = open(&dir).await;
        let r = request(&p, 5);
        assert_eq!(prior(&p, &r).await.unwrap_err().code, ErrorCode::OutcomeUnknown);
        let e = spare(&p, &r.asset, Decimal::ONE).await.unwrap_err();
        assert!(e.code == ErrorCode::InsufficientBalance && e.message.contains("не читается"), "{e}");
        let other = Asset { contract: Some(fills()[0].order.q.dst), ..r.asset.clone() };
        assert_ne!(other.contract, Some(coin));
        assert_eq!(spare(&p, &other, Decimal::ONE).await.is_ok(), other_coin_sells);
        assert!(pending(&p, DEAL).await.unwrap().is_none() && complete(&p).is_err());
        let next = marker(&p, &TradeRequest { deal_id: "next".into(), ..r }, 300);
        assert!(p.ctx.journal.db().ledger().orders.tristero.begin(&next.key, next.row("next")).is_none());
    }
}
