//! Файл: core/return_wait_tests/data.rs
//! Что делает: решение 681 на записанной паре сделок ATS 25.12.2026 — кого учёт счёта (remain_others.rs) считает «в пути
//! сюда»: дефект без признака, готовящийся сосед, снятый признак, открытые выводы реестра 524, второе кольцо (остаток «не
//! присвоено» против готовящегося возврата), доли двух возвратов, тексты причин. Баланс счёта — параметр теста: сырых
//! ответов биржи в записи нет.
//! Кто вызывает: cargo test. От чего зависит: core/return_wait_tests/mod.rs.

use super::*;
use crate::core::credit_base::outsider_of;
use crate::core::credit_fact::{Basis, CreditFact};
use crate::core::credit_snap::{NoSnap, Way};
use crate::core::remain_others::on_account;

const ZERO: Decimal = Decimal::ZERO;

/// Запись: обе решили вернуться, обе ждали, обе сорвались через 20 минут с одним текстом, хотя оба прежних вывода биржа
/// закрыла через 7 с.
#[test]
fn both_returns_waited_for_each_other_until_the_limit() {
    let text = include_str!("../../../tests/data/return_wait_2026-12-25/journal.json");
    let rows: Vec<Value> = serde_json::from_str(text).unwrap();
    let at = |id: u64| -> chrono::DateTime<Utc> {
        rows.iter().find(|r| r["id"] == id).unwrap()["at"].as_str().unwrap().parse().unwrap()
    };
    for (start, end) in [(51621222, 51638532), (51621220, 51638539)] {
        assert_eq!((at(end) - at(start)).num_minutes(), 20);
    }
    assert!((at(51621296) - at(51621222)).num_seconds() < 7, "реестр 524 давно пуст");
}

/// Дефект: без признака каждая для другой — «в пути сюда», снимка нет ни у одной.
#[tokio::test]
async fn without_the_flag_each_blocks_the_other() {
    let deals = pair(1);
    let s = stand(1, 1, &deals).await;
    for (me, other) in [(0, 1), (1, 0)] {
        let o = on_account(&s.core, &deals[me], &v("mexc"));
        assert_eq!(o.unclear, vec![deals[other].id.clone()]);
        assert_eq!(outsider_of(ZERO, &o, ZERO), None);
    }
}

/// Обе готовятся — друг другу не мешают; снятый признак снова делает соседа видимым (главная защита чужих монет).
#[tokio::test]
async fn preparing_neighbour_is_invisible_until_it_asks() {
    let deals = pair(2);
    let s = stand(2, 1, &deals).await;
    let mut tries = [preparing(&deals[0]), preparing(&deals[1])];
    let see = |me: usize| on_account(&s.core, &deals[me], &v("mexc"));
    let foreign = Decimal::from(7);
    for me in [0, 1] {
        assert!(see(me).unclear.is_empty() && see(me).qty.is_zero());
        assert_eq!(outsider_of(foreign, &see(me), ZERO), Some(foreign), "посторонние остаются посторонними");
    }
    for (me, other) in [(0usize, 1usize), (1, 0)] {
        let before = see(me);
        tries[other].ask();
        let after = see(me);
        assert_eq!(after.unclear, vec![deals[other].id.clone()]);
        assert_ne!(before.unclear, after.unclear, "снятие во время чтения — «учёт сдвинулся»");
        assert_eq!(outsider_of(foreign, &after, ZERO), None);
        tries[other].next();
        assert!(see(me).unclear.is_empty(), "доказанно не ушёл — снова готовится");
    }
}

/// Признак — только про эту площадку.
#[tokio::test]
async fn the_flag_belongs_to_one_venue() {
    let deals = pair(3);
    let _t = preparing(&deals[0]);
    assert!(super::super::return_prep::waiting(&deals[0].id, &v("mexc")));
    assert!(!super::super::return_prep::waiting(&deals[0].id, &v("gate")));
}

/// Прежний вывод соседа ещё открыт в реестре 524 — сосед «неясен», как раньше; свой открытый вывод соседу не мешает.
#[tokio::test]
async fn open_withdrawal_of_the_neighbour_keeps_it_unclear() {
    let deals = pair(4);
    let s = stand(4, 1, &deals).await;
    let _flags = [preparing(&deals[0]), preparing(&deals[1])];
    let own = registry(&deals[0]);
    let o = on_account(&s.core, &deals[0], &v("mexc"));
    assert!(o.unclear.is_empty() && o.chain_open.len() == 1, "открыт только свой вывод");
    let o = on_account(&s.core, &deals[1], &v("mexc"));
    assert_eq!(o.unclear, vec![deals[0].id.clone()]);
    assert!(o.words.iter().any(|w| w.contains("готовит возврат сюда")));
    assert_eq!(outsider_of(ZERO, &o, ZERO), None);
    drop(own);
    assert!(on_account(&s.core, &deals[1], &v("mexc")).unclear.is_empty());
}

/// Зачисление на MEXC: запись `q`, решённая доля и остаток — как задано.
fn credit(q: Decimal, share: Option<Decimal>, rest: Option<Decimal>, sec: i64) -> Option<Box<CreditFact>> {
    let at = chrono::DateTime::from_timestamp(1_798_200_000 + sec, 0).unwrap();
    Some(Box::new(CreditFact {
        venue: v("mexc"),
        record: q,
        outsider: Some(ZERO),
        outsider_at: Some(at),
        share,
        basis: share.map(|_| Basis::Balance),
        at,
        rest,
        reread: None,
    }))
}

/// Второе кольцо: X на MEXC с остатком «не присвоено», Y готовит возврат. Y не мешает X решить остаток, пока реестр 524
/// пуст; открыт вывод Y или вывод уже запрошен — мешает.
#[tokio::test]
async fn rest_does_not_wait_for_a_preparing_return() {
    let [mut x, y] = pair(5);
    (x.at, x.transit_to, x.step) = (v("mexc"), None, Step::WaitingHuman);
    x.credit = credit(x.qty, Some(x.qty), Some(Decimal::ONE), 0);
    let s = stand(5, 1, &[x.clone(), y.clone()]).await;
    let busy = || crate::core::credit_rest::busy(&s.core, &x, &on_account(&s.core, &x, &v("mexc")));
    assert!(busy().is_some(), "без признака — кольцо");
    let mut t = preparing(&y);
    assert_eq!(busy(), None);
    let open = registry(&y);
    assert!(busy().is_some());
    drop(open);
    t.ask();
    assert!(busy().is_some());
}

/// Оба снимка сняты до обеих отправок. Депозиты видны в любом порядке — каждая сделка получает ровно свою запись.
#[tokio::test]
async fn two_returns_get_exactly_their_own_records() {
    let mut deals = pair(6);
    for (i, d) in deals.iter_mut().enumerate() {
        (d.at, d.transit_to, d.step) = (v("mexc"), None, Step::Selling);
        d.credit = credit(d.qty, None, None, i as i64);
    }
    let s = stand(6, 1, &deals).await;
    let share = |i: usize, fact: Decimal| {
        let o = on_account(&s.core, &deals[i], &v("mexc"));
        let r = crate::core::credit_queue::split_for(&s.core, &deals[i], fact, &o, false);
        r.and_then(|x| x.share_of(&deals[i].id))
    };
    let (a, b) = (deals[0].qty, deals[1].qty);
    assert_eq!((share(0, a), share(1, a)), (Some(a), None), "видна только первая");
    assert_eq!((share(0, a + b), share(1, a + b)), (Some(a), Some(b)));
}

/// Причина называет мешающую сделку; ключ строки журнала меняется с причиной, а не с числами.
#[test]
fn the_reason_names_the_deal() {
    let way = |here: &str, prep: &str| {
        let list = |x: &str| if x.is_empty() { vec![] } else { vec![x.to_string()] };
        NoSnap::Way(Way { here: list(here), prep: list(prep), ..Default::default() })
    };
    assert_eq!(way("B", "").text("ATS"), "в пути сюда сделки B");
    assert!(way("", "B").text("ATS").contains("готовят возврат сюда"));
    assert_ne!(way("B", "").key(), way("", "B").key());
    assert_eq!(NoSnap::Locked(Decimal::ONE).key(), NoSnap::Locked(Decimal::TWO).key());
    let unread = |e: &str| NoSnap::Unread(Some(crate::gateway::errors::ErrorCode::Unreachable), e.into());
    assert_eq!(unread("a").key(), unread("b").key());
    assert_eq!((unread("ответ биржи").text("ATS").as_str(), unread("ответ биржи").full()), ("баланс не прочитан (Unreachable)", Some("ответ биржи")));
    assert_ne!(NoSnap::Busy.key(), NoSnap::Shifted.key());
}
