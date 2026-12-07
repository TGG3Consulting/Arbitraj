//! Тесты core/presell_seen.rs: одно событие на монету и площадку продажи до смены причины; счётчик повторов; текст.
//! Числа — из живого случая CREO 29.11.2026 (сделка 20261129173546231CREO, plan.size.why из /api/deals).

use super::*;
use std::str::FromStr;

fn cut(kind: Option<NoCredit>) -> Cut {
    let (kind_text, todo) = explain(kind);
    Cut {
        ticker: "CREO".into(),
        address: None,
        buy_on: VenueId("mexc".into()),
        sell_on: VenueId("bsc_dex".into()),
        want: Decimal::from_str("268869.8").unwrap(),
        checked: Decimal::from_str("46842.197721505726544103").unwrap(),
        profit_was: Decimal::from_str("38.0496").unwrap(),
        profit_now: Some(Decimal::from_str("9.846").unwrap()),
        kind,
        kind_text: kind_text.into(),
        todo: todo.into(),
        why: String::new(),
        at: Utc::now(),
        count: 0,
    }
}

#[test]
fn one_event_per_coin_until_reason_changes() {
    let s = Seen::default();
    assert!(s.note(cut(Some(NoCredit::Node))));
    assert!(!s.note(cut(Some(NoCredit::Node))));
    assert!(s.note(cut(Some(NoCredit::Unproven))));
    let l = s.list();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].count, 3);
    assert_eq!(l[0].kind, Some(NoCredit::Unproven));
}

#[test]
fn text_has_coin_amounts_reason_and_todo() {
    let t = text(&cut(Some(NoCredit::Off)), "USDT");
    assert!(t.contains("CREO (mexc → bsc_dex)"), "{t}");
    assert!(
        t.contains("268869.8") && t.contains("46842.197721505726544103"),
        "{t}"
    );
    assert!(t.contains("38.0496 USDT → прибыль 9.846 USDT"), "{t}");
    assert!(t.contains("presell.balance_slot_scan"), "{t}");
}
