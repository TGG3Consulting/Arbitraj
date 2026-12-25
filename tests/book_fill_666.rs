//! Файл: tests/book_fill_666.rs
//! Что проверяет: решение 666 — исполнимое количество по стакану биржи без ложной нехватки. Объёмы — живые отказы VR
//! eth_dex → mexc 25.12 (163,82; 114,75; 93,40 при h = 0,7) и сетка вокруг них; стакан — запись BingX CAKE 23.11 (стакана
//! VR в журнале нет). Продажа одна и после монет своих идущих сделок (ride_marginal.rs): там сумма двух количеств
//! длиннее Decimal. Настоящая нехватка — отказ с прежним текстом.
//! Кто вызывает: cargo test. От чего зависит: tests/{size_common, sieve_common}, arb::core::{ride_quote, costs_quote}.

#[path = "size_common/cost_recording.rs"]
#[allow(dead_code)]
mod cost_recording;
mod sieve_common;
mod size_common;

use arb::core::costs_quote::enough_qty;
use arb::core::ride_quote::marginal;
use arb::core::types::Side;
use arb::gateway::frozen::walk;
use cost_recording::recording;
use rust_decimal::Decimal;
use size_common::d;

/// Журнал 25.12: запрос и сколько «хватало».
const LIVE: [&str; 2] = [
    "234.02857142857142857142857143",
    "234.028571428571428571428571",
];

#[tokio::test]
async fn full_requests_are_never_short() {
    let (rec, _) = recording().await;
    let book = sieve_common::frozen(&rec, Side::Sell);
    let h = d("0.7");
    assert_eq!((d("163.82") / h).to_string(), LIVE[0]);
    // Так терялся знак: 8000 монет идущей сделки впереди.
    let ahead = d("8000");
    assert_eq!((d(LIVE[0]) + ahead - ahead).to_string(), LIVE[1]);
    let live = [16_382, 11_475, 9_340];
    for off in ["0", "500", "1500.5", "8000", "20000"].map(d) {
        let before = book.price(off);
        for c in (5_000..=20_000i64).step_by(7).chain(live) {
            let qty = Decimal::new(c, 2) / h;
            assert!(qty > rec.bids[0].qty, "нужно больше одного уровня");
            let alone = book.price(qty);
            assert_eq!(alone.fillable_qty, qty);
            let mine = marginal(&book.price(qty + off), &before, qty, off);
            enough_qty("mexc", mine.fillable_qty, qty).unwrap();
            assert_eq!(mine.fillable_qty, qty);
        }
    }
}

#[tokio::test]
async fn real_shortage_keeps_its_text() {
    let (rec, _) = recording().await;
    let book = sieve_common::frozen(&rec, Side::Sell);
    let depth: Decimal = rec.bids.iter().map(|l| l.qty).sum();
    let off = d("8000");
    for more in ["0.001", "100"] {
        let qty = depth - off + d(more);
        let mine = marginal(&book.price(qty + off), &book.price(off), qty, off);
        let left = depth - off;
        let e = enough_qty("mexc", mine.fillable_qty, qty).unwrap_err();
        let text = format!("mexc: глубины хватает на {left} из {qty}");
        assert_eq!(e.to_string(), text);
        assert_eq!(walk(&rec.bids, qty + off).0, depth);
    }
}
