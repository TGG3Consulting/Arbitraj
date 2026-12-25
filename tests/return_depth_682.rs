//! Файл: tests/return_depth_682.rs
//! Что делает: решение 682 на записанных покупателях ATS 25.12.2026 — две наши сделки продают на одной бирже: порознь каждая
//! считала стакан своим, вместе выручка меньше, и порядок прихода её не меняет. Снимок у биржи один. Соседа нет — оценка
//! прежняя до последнего знака. Количества — параметры теста; площадки и комиссия вывода — стенд tests/deod_661_common.
//! Кто вызывает: cargo test. От чего зависит: arb::core (relay_part_target, relay_value, return_depth).
mod deod_661_common;
mod return_depth_682_common;

use arb::core::relay_value::{value_parts, value_parts_s};
use arb::core::return_depth::near;
use arb::core::types::Side;
use deod_661_common::*;
use return_depth_682_common::*;
use rust_decimal::Decimal;

const A: &str = "8360.84";
const B: &str = "3939.28";
const FIRST: &str = "11:35:15.699";

/// Стенд: на poloniex — записанные покупатели, на bingx (здесь) — одна цена.
async fn book(name: &str, at: &str) -> Stand {
    let s = stand(&format!("682-{name}"), level("0.04", "1000000")).await;
    s.units_known();
    *s.polo.0.bids.lock().unwrap() = recorded(at);
    s
}

/// Выручка на бирже до затрат: сделка на `n` монет, раньше неё — `ahead`.
async fn gross(s: &Stand, n: &str, ahead: Option<&str>) -> Decimal {
    drop_deal(&s.core, "682-N");
    if let Some(q) = ahead {
        put(&s.core, rider("682-N", "bsc_dex", "poloniex", q));
    }
    let before = *s.polo.0.quotes.lock().unwrap();
    let (p, part) = price(&s.core, &ours(n), "poloniex", None).await;
    assert_eq!(*s.polo.0.quotes.lock().unwrap() - before, 1, "снимок стакана один");
    assert!(part.is_none());
    let p = p.unwrap();
    // Комиссия биржи (0,1 %) — только со своей части.
    assert_eq!(p.net.round_dp(9), (p.proceeds * d("0.999")).round_dp(9));
    p.proceeds.round_dp(7)
}

#[test]
fn two_returns_share_one_book_in_both_orders() {
    big(async {
        let s = book("ats", FIRST).await;
        let (a, b) = (gross(&s, A, None).await, gross(&s, B, None).await);
        assert_eq!((a, b, a + b), (d("368.8333217"), d("176.3382412"), d("545.1715629")));
        let (b2, a2) = (gross(&s, B, Some(A)).await, gross(&s, A, Some(B)).await);
        assert_eq!((b2, a2), (d("169.4764072"), d("361.9714877")));
        assert_eq!((a + b2, b + a2), (d("538.3097289"), d("538.3097289")));
    });
}

/// Обе партии в верхнем уровне: сосед ничего не отнимает.
#[test]
fn a_deep_top_level_needs_no_correction() {
    big(async {
        let s = book("deep", "11:55:15.949").await;
        assert_eq!(gross(&s, A, None).await, gross(&s, A, Some(B)).await);
    });
}

/// Соседа нет: ни записи, ни строки журнала; числа — те же, что у прямого расчёта и у котировки снимка.
#[test]
fn without_a_neighbour_nothing_changes() {
    big(async {
        let s = book("alone", FIRST).await;
        let (x, to) = (ours(A), v("poloniex"));
        assert!(near(&s.core, &x, &to, &asset()).is_none());
        let (got, part) = price(&s.core, &x, "poloniex", None).await;
        let got = got.unwrap();
        let old = value_parts(&s.core, &x.at, &to, &asset(), x.qty, None).await.unwrap();
        let raw = value_parts_s(&s.core, &x.at, &to, &asset(), x.qty, None, None, None).await.unwrap();
        assert_eq!((&got, part), (&old, None));
        assert_eq!(raw, (old, None));
        let q = s.polo.frozen(&asset(), Side::Sell).price(d(A));
        assert_eq!((got.net, got.avg), (d(A) * q.avg_price - q.costs[0].amount, q.avg_price));
        assert!(!got.crowded);
        assert!(journal(&s.core, "раньше нас продадут").await.is_empty());
    });
}

/// Глубины на двоих нет: нам — то, что осталось после соседа, «здесь» — на том же количестве. Соседи забрали всё — цель
/// оценена в ноль с отметкой, а не с ошибкой.
#[test]
fn short_book_leaves_the_rest_after_the_neighbour() {
    big(async {
        let s = book("short", FIRST).await;
        // Без последнего уровня записи в стакане 10 545,02 монеты.
        s.polo.0.bids.lock().unwrap().pop();
        put(&s.core, rider("682-N", "bsc_dex", "poloniex", B));
        let x = ours(A);
        let (p, part) = price(&s.core, &x, "poloniex", None).await;
        let (left, here) = part.unwrap();
        assert_eq!(left, d("6605.74"));
        assert_eq!(p.unwrap().proceeds.round_dp(7), d("286.5021877"));
        assert_eq!(here.round_dp(6), (left * d("0.04") * d("0.999")).round_dp(6));
        // Глубина здесь меньше того, что осталось там, — берётся она.
        let (p, part) = price(&s.core, &x, "poloniex", Some(d("5000"))).await;
        assert_eq!((part.unwrap().0, p.unwrap().crowded), (d("5000"), false));

        put(&s.core, rider("682-N", "bsc_dex", "poloniex", "11000"));
        let (p, part) = price(&s.core, &x, "poloniex", None).await;
        let p = p.unwrap();
        assert!(p.crowded && p.net <= Decimal::ZERO && part.is_none(), "{p:?}");
        let said = journal(&s.core, "раньше нас продадут").await;
        assert!(said.iter().all(|l| l.contains("682-N")), "{said:?}");
        assert!(said.last().unwrap().contains("11000 DEOD; "), "{said:?}");
    });
}

/// Снимок взят, а с соседом не посчиталось (здесь на оставшуюся часть котировки нет) — оценка без него по тому же снимку.
#[test]
fn a_failure_after_the_snapshot_does_not_ask_again() {
    big(async {
        let s = book("again", FIRST).await;
        s.polo.0.bids.lock().unwrap().pop();
        s.bingx.0.bids.lock().unwrap().clear();
        put(&s.core, rider("682-N", "bsc_dex", "poloniex", B));
        let before = *s.polo.0.quotes.lock().unwrap();
        let (p, part) = price(&s.core, &ours(A), "poloniex", None).await;
        assert_eq!(*s.polo.0.quotes.lock().unwrap() - before, 1, "снимок стакана один");
        assert_eq!((p.unwrap().proceeds.round_dp(7), part), (d("368.8333217"), None));
        assert_eq!(journal(&s.core, "посчитать с ними не вышло").await.len(), 1);
    });
}
