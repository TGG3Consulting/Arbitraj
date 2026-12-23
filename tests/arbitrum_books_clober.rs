//! Файл: tests/arbitrum_books_clober.rs
//! Что делает: решение 585 ч. 4 (группа 1, Б1) — Clober V1 на записи своего узла (books.py --which clober): расчёт бота
//! (quote/levels_pricing.rs, правило Rule::Clober) на каждой записанной сумме обеих сторон = view-квотер
//! getExpectedAmount рынка (вход, выход) на том же блоке; суммы — от 0.001 до 10^6 целых (меньше лота и больше книги).
//! Запись — публичный узел (блок и сверка вторым узлом — tests/data/arbitrum_books_cmp_*/README.md): все 54 рынка
//! фабрики пусты — квотер даёт 0, расчёта нет.
//! Кто вызывает: cargo test. От чего зависит: только запись. Моков нет.
#[path = "books_common/mod.rs"]
mod common;

use arb::venues::bsc_dex::quote::levels_pricing::quote;

#[test]
fn clober_math_equals_get_expected_amount() {
    let rec = common::read("arbitrum_books_clober_2", "book.json");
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
    assert!(n > 0, "в записи нет сумм");
    println!("сверено сумм: {n}");
}
