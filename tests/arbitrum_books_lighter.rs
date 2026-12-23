//! Файл: tests/arbitrum_books_lighter.rs
//! Что делает: решение 585 ч. 4 (группа 1) — Lighter V1 на записи своего узла (books.py --which lighter): заявки книги
//! кратны лоту и цене (FullMath.mulDiv без остатка — иначе контракт откатывает обмен), книга строится, расчёт продажи и
//! покупки (Rule::Lighter) не убывает по входу. Сверка с исполнением — tests/arbitrum_books_sim.rs (view-квотера у
//! Lighter нет). До записи — #[ignore]; снятие охраняет record_ignore_guard.rs.
//! Кто вызывает: cargo test. От чего зависит: только запись. Моков нет.
#[path = "books_common/mod.rs"]
mod common;

use alloy_primitives::U256;
use arb::venues::bsc_dex::quote::levels_pricing::quote;

#[test]
#[ignore = "нет записи: tools/arbitrum_record/books.py --which lighter (узел Arbitrum)"]
fn lighter_orders_are_lot_exact_and_fill_grows() {
    let rec = common::read("arbitrum_books_lighter_", "book.json");
    for b in rec["books"].as_array().expect("книги") {
        let book = common::lighter(b);
        for (i, side) in book.sides.iter().enumerate() {
            let Some(first) = side.first() else { continue };
            let mut prev = U256::ZERO;
            for k in 1..=8u64 {
                let amount = first.in_full * U256::from(k) / U256::from(4u8);
                if let Some(q) = quote(&book, book.tokens[i], true, amount) {
                    assert!(q.fill.received >= prev && q.fill.spent <= amount, "{} сторона {i}", b["book"]);
                    prev = q.fill.received;
                }
            }
        }
    }
}
