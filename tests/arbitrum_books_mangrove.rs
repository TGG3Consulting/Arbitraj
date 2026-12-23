//! Файл: tests/arbitrum_books_mangrove.rs
//! Что делает: решение 585 ч. 4 (группа 1, Б1, Б3) — Mangrove на записи своего узла (books.py --which mangrove): расчёт
//! бота (Rule::Mangrove: целые офферы, частичный — outboundFromInbound тика, комиссия стороны) на каждой сумме = последняя
//! строка simulateMarketOrderByVolume MgvReader (totalGot за комиссией, totalGave); газ офферов шага (gas_of) ≥ totalGasreq
//! читателя (у нас ещё offer_gasbase). До записи — #[ignore]; снятие охраняет record_ignore_guard.rs.
//! Кто вызывает: cargo test. От чего зависит: только запись. Моков нет.
#[path = "books_common/mod.rs"]
mod common;

use arb::venues::bsc_dex::quote::levels_pricing::{gas_of, quote};

#[test]
#[ignore = "нет записи: tools/arbitrum_record/books.py --which mangrove (узел Arbitrum)"]
fn mangrove_math_equals_reader_simulation() {
    let rec = common::read("arbitrum_books_mangrove_", "book.json");
    let mut n = 0;
    for m in rec["markets"].as_array().expect("рынки") {
        let book = common::mangrove(&rec, m);
        for s in m["sides"].as_array().expect("стороны") {
            let tin = common::a(&s["inbound"]);
            for row in s["sim"].as_array().expect("симуляции") {
                let Some(last) = row["volume"].as_array().and_then(|v| v.last()) else { continue };
                let (got, gave, gasreq) = (common::big(&last[0]), common::big(&last[1]), last[2].as_u64().expect("газ"));
                let amount = common::big(&row["amount"]);
                let ours = quote(&book, tin, true, amount).expect("расчёт");
                assert_eq!((ours.fill.received, ours.fill.spent), (got, gave), "{} {amount}", m["tkn0"]);
                assert!(gas_of(&book, tin, Some(amount)) >= gasreq, "газ офферов меньше gasreq");
                n += 1;
            }
        }
    }
    println!("сверено сумм: {n}");
}
