//! Файл: tests/bsc_dex_graph_usable_rank.rs
//! Что делает: правило ранга топа пары графа (pools/quoter_marks.rs usable, задача settle-bsc-regress 29.11.2026):
//! мелкий пул со сверенными обеими сторонами не выше глубокого пула с одной сверенной стороной; сверенный — выше
//! несверенного. Живой бот BSC 29.11.2026 (сборка e8fe375c5): первым ключом было число сверенных сторон — мелкие
//! pancakeswap_v2 / sphynx_swap вытесняли глубокий пул, отказ «ни один путь не взял первую долю объёма».
//! Кто вызывает: cargo test.
//! От чего зависит: venues/bsc_dex/pools/quoter_marks.rs (bit, usable).

use arb::core::types::Side;
use arb::venues::bsc_dex::pools::quoter_marks::{bit, usable};
use rust_decimal::Decimal;

/// Ключ порядка топа, как в pools/graph.rs build: (допущенная глубина, полная глубина) по убыванию.
fn key(mask: u8, buy: i64, sell: i64) -> (Decimal, Decimal) {
    let (b, s) = (Decimal::from(buy), Decimal::from(sell));
    (usable(mask, b, s), b.max(s))
}

#[test]
fn deep_one_side_beats_shallow_both_sides() {
    let both = bit(Side::Buy) | bit(Side::Sell);
    let deep = key(bit(Side::Buy), 50_000, 300);
    let shallow = key(both, 400, 350);
    assert!(deep > shallow);
}

#[test]
fn verified_beats_unverified_deeper() {
    let verified = key(bit(Side::Sell), 100, 900);
    let unverified = key(0, 80_000, 80_000);
    assert!(verified > unverified);
}

#[test]
fn unverified_side_depth_not_counted() {
    // Сверена только продажа: глубина покупки в допущенную не входит.
    assert_eq!(
        usable(bit(Side::Sell), Decimal::from(10_000), Decimal::from(7)),
        Decimal::from(7)
    );
    assert_eq!(usable(0, Decimal::from(1), Decimal::from(1)), Decimal::ZERO);
}
