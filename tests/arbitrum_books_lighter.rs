//! Файл: tests/arbitrum_books_lighter.rs
//! Что делает: решение 585 ч. 4 (группа 1) — Lighter V1 на записи публичного узла Arbitrum (books.py --which lighter,
//! блок и сверка вторым узлом — tests/data/arbitrum_books_cmp_*/README.md): заявки кратны лоту и цене (FullMath.mulDiv
//! без остатка — иначе контракт откатывает обмен); по каждой стороне каждой книги — случаи «минимальный шаг» (вход меньше
//! лота / цены — исполнения нет), «уровень снят» (вход ровно на лучший уровень — после обмена его в книге нет, лучшим
//! становится следующий), «остатка книги не хватает» (вход больше всей книги — исполнено не целиком), выход не убывает
//! по входу. Сверка с исполнением модулем — tests/arbitrum_books_sim.rs (view-квотера у Lighter нет).
//! Кто вызывает: cargo test. От чего зависит: только запись. Моков нет.
#[path = "books_common/mod.rs"]
mod common;

use alloy_primitives::U256;
use arb::core::types::book_levels::Rule;
use arb::venues::bsc_dex::quote::levels_pricing::{after, quote};

#[test]
fn lighter_orders_are_lot_exact_and_fill_grows() {
    let rec = common::read("arbitrum_books_lighter_2", "book.json");
    let mut sides = 0;
    for b in rec["books"].as_array().expect("книги") {
        let book = common::lighter(b);
        let Rule::Lighter { size_tick, price_mult, .. } = book.rule else { panic!("правило") };
        for (i, side) in book.sides.iter().enumerate() {
            let (Some(first), tin) = (side.first(), book.tokens[i]) else { continue };
            sides += 1;
            // Минимальный шаг: меньше лота (продажа базы) или меньше цены одного лота (покупка).
            let step = if i == usize::from(book.tokens[1] == common::a(&b["token0"])) { size_tick } else { price_mult };
            assert!(quote(&book, tin, true, step - U256::from(1u8)).is_none(), "{} сторона {i}: шаг", b["book"]);
            // Уровень снят: вход ровно на лучший уровень.
            let q = quote(&book, tin, true, first.in_full).expect("лучший уровень");
            let next = after(&book, tin, &q.fill).expect("книга после");
            assert_eq!(next.sides[i].len() + 1, side.len(), "{}: уровень не снят", b["book"]);
            assert_eq!(next.sides[i].first(), side.get(1), "{}: лучший после снятия", b["book"]);
            // Остатка книги не хватает: вход в 10^6 раз больше всей стороны.
            let all = side.iter().fold(U256::ZERO, |s, l| s + l.in_full);
            let big = quote(&book, tin, true, all * U256::from(1_000_000u64)).expect("вся книга");
            assert!(!big.complete && big.fill.spent <= all, "{}: книга не вся", b["book"]);
            let mut prev = U256::ZERO;
            for k in 1..=8u64 {
                if let Some(x) = quote(&book, tin, true, all * U256::from(k) / U256::from(8u8)) {
                    assert!(x.fill.received >= prev, "{} сторона {i}: выход убыл", b["book"]);
                    prev = x.fill.received;
                }
            }
        }
    }
    assert!(sides > 0, "в записи нет ни одной непустой стороны");
}
