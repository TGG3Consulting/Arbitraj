//! Файл: tests/sell_split_edges_661.rs
//! Что делает: решение 661 на живом ядре (стенд tests/deod_661_common) — края первой продажи: пределы пары, пыль, пустой
//! стакан, неизвестный исход, две сделки одной монеты с отставшим балансом.
//! Кто вызывает: cargo test. От чего зависит: arb::core (sell, ledger), tests/deod_661_common.
mod deod_661_common;

use arb::core::deal::Step;
use arb::core::sell::sell_or_stuck;
use deod_661_common::shop::Reply;
use deod_661_common::*;
use rust_decimal::Decimal;

const ID: &str = "661-EDGE";
const TOP: &str = "82216.39";

/// Один лимитный ордер на годный верх.
fn top() -> (bool, Decimal, Decimal) {
    (false, d(TOP), d("0.0122"))
}

/// Предел суммы пары: 1 308 — часть целиком; 500 — 40 983,60 по 0,0122, дальше следующим кругом.
#[test]
fn pair_sum_limit_splits_the_top() {
    big(async {
        let s = stand("limit-1308", frame(N67)).await;
        s.pairs(Some("1308"));
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        assert_eq!(s.orders(), vec![top()]);
        let s = stand("limit-500", frame(N67)).await;
        s.pairs(Some("500"));
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let t = s.lines(ID);
        let part = (false, d("40983.60"), d("0.0122"));
        assert_eq!(s.orders(), vec![part, part], "{t:#?}");
        assert_eq!(s.saved(ID).step, Step::WaitingHuman, "{t:#?}");
    });
}

/// №21: хвост 76,51 не вывести и не продать — пыль, сделка закрыта; часть исполнена не вся — остаток не пыль, он
/// продаётся следующим ордером.
#[test]
fn dust_tail_closes_the_deal() {
    big(async {
        let s = stand("dust", frame(N21)).await;
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let (x, t) = (s.saved(ID), s.lines(ID));
        assert_eq!(s.orders(), vec![(false, d("113485.35"), d("0.0122"))], "{t:#?}");
        assert_eq!((x.step, x.dust), (Step::Closed, d("76.51")), "{t:#?}");
        assert!(t.iter().any(|l| l.starts_with("Пыль 76.51: по стакану 0.0096")), "{t:#?}");
        let s = stand("dust-partial", frame(N21)).await;
        s.replies(&[Reply::Upto("100000")]);
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        let (x, t) = (s.saved(ID), s.lines(ID));
        let sold: Vec<_> = s.orders().iter().map(|o| o.1).collect();
        assert_eq!(sold, vec![d("113485.35"), d("13485.35")], "{t:#?}");
        assert_eq!((x.step, x.dust), (Step::Closed, d("76.51")), "{t:#?}");
    });
}

/// Стакана нет — прежний путь «нет котировки»: ордеров нет, решает человек.
#[test]
fn empty_book_goes_the_old_way() {
    big(async {
        let s = stand("nobook", vec![]).await;
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        assert!(s.orders().is_empty());
        assert_eq!(s.saved(ID).step, Step::WaitingHuman, "{:#?}", s.lines(ID));
    });
}

/// Ответа на часть нет — исход неизвестен: второго ордера нет, сделка остановлена.
#[test]
fn unknown_outcome_halts() {
    big(async {
        let s = stand("lost", frame(N67)).await;
        s.replies(&[Reply::Lost]);
        sell_or_stuck(&s.core, deal(ID, Q, "960")).await;
        assert_eq!(s.orders(), vec![top()]);
        assert_eq!(s.saved(ID).step, Step::Halted, "{:#?}", s.lines(ID));
    });
}

/// Две сделки одной монеты, баланс биржи отстаёт (показывает всё и после продажи): каждая продаёт не больше своего.
#[test]
fn two_deals_with_a_late_balance_sell_only_their_own() {
    big(async {
        let s = stand("two", frame(N67)).await;
        let all = d(Q) * Decimal::TWO;
        *s.bingx.0.coin.lock().unwrap() = all;
        s.bingx.0.coin_after.lock().unwrap().extend([all, all, all]);
        s.bingx.0.after_order.lock().unwrap().extend([frame(N67), frame(N67)]);
        let (a, b) = (deal("661-A", Q, "960"), deal("661-B", Q, "960"));
        for x in [&a, &b] {
            arb::core::ledger::save(&s.core, x).await;
        }
        tokio::join!(sell_or_stuck(&s.core, a), sell_or_stuck(&s.core, b));
        assert_eq!(s.orders()[0], top());
        for id in ["661-A", "661-B"] {
            let (x, t) = (s.saved(id), s.lines(id));
            let sold: Decimal = x.sells.iter().map(|r| r.filled_qty).sum();
            assert!(sold >= d(TOP) && sold + x.qty + x.dust == d(Q), "{t:#?}");
        }
    });
}
