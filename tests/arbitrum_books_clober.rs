//! Файл: tests/arbitrum_books_clober.rs
//! Что делает: решение 585 ч. 4 (группа 1, Б1) — Clober V1 на записи своего узла (books.py --which clober): расчёт бота
//! (quote/levels_pricing.rs, правило Rule::Clober) на каждой записанной сумме обеих сторон = view-квотер
//! getExpectedAmount рынка (вход, выход) на том же блоке. До записи — #[ignore]; снятие охраняет record_ignore_guard.rs.
//! Кто вызывает: cargo test. От чего зависит: только запись. Моков нет.
#[path = "books_common/mod.rs"]
mod common;

use arb::venues::bsc_dex::quote::levels_pricing::quote;

#[test]
#[ignore = "нет записи: tools/arbitrum_record/books.py --which clober (узел Arbitrum)"]
fn clober_math_equals_get_expected_amount() {
    let rec = common::read("arbitrum_books_clober_", "book.json");
    let mut n = 0;
    for m in rec["markets"].as_array().expect("рынки") {
        let book = common::clober(m);
        for q in m["quotes"].as_array().expect("котировки") {
            let Some(h) = q["expected"]["result"].as_str() else { continue };
            let word = |i: usize| alloy_primitives::U256::from_str_radix(&h[2 + 64 * i..2 + 64 * (i + 1)], 16).expect("слово");
            let (inp, out) = (word(0), word(1));
            let ours = quote(&book, common::a(&q["token_in"]), true, common::big(&q["amount"]));
            match ours {
                Some(x) => assert_eq!((x.fill.spent, x.fill.received), (inp, out), "{} {}", m["market"], q["amount"]),
                None => assert!(out.is_zero(), "{}: расчёта нет, квотер дал {out}", m["market"]),
            }
            n += 1;
        }
    }
    println!("сверено сумм: {n}");
}
