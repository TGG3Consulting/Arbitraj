//! Файл: tests/arbitrum_books_sim.rs
//! Что делает: решение 585 ч. 4 (группа 1, И2) — модули шага книг до развёртывания (books_sim.py: eth_simulateV1 —
//! создание CloberV1Module / LighterV1Module / MangroveModule из contracts/out/newfam, swap шага BALANCER): у каждого
//! случая обмен прошёл, выход кошелька W = расчёт бота на записанной книге того же блока (books.py), на модуле
//! остатков нет. До записи — #[ignore]; снятие охраняет record_ignore_guard.rs.
//! Кто вызывает: cargo test. От чего зависит: только записи. Моков нет.
#[path = "books_common/mod.rs"]
mod common;

use alloy_primitives::U256;
use arb::venues::bsc_dex::quote::levels_pricing::quote;

fn word(h: &serde_json::Value) -> U256 {
    let s = h["returnData"].as_str().expect("ответ");
    U256::from_str_radix(&s[2..66], 16).expect("слово")
}

#[test]
#[ignore = "нет записи: tools/arbitrum_record/books_sim.py (узел Arbitrum, после books.py)"]
fn module_output_equals_bot_math() {
    let sim = common::read("arbitrum_books_sim_", "sim.json");
    for c in sim["cases"].as_array().expect("случаи") {
        assert_eq!(c["swap_ok"], true, "{}: обмен модуля откатился: {}", c["name"], c["result"]);
        let which = c["which"].as_str().expect("вид");
        let rec = common::read(&format!("arbitrum_books_{which}_"), "book.json");
        assert_eq!(rec["block"], c["book_block"], "книга и симуляция — с разных записей");
        let calls = &c["result"][0]["calls"];
        let at = c["swap_at"].as_u64().expect("номер") as usize;
        let got = word(&calls[at + 2]);
        assert!(word(&calls[at + 3]).is_zero() && word(&calls[at + 4]).is_zero(), "остаток на модуле");
        let (tin, amount) = (common::a(&c["token_in"]), common::big(&c["amount"]));
        let books: Vec<_> = match which {
            "clober" => rec["markets"].as_array().expect("рынки").iter().map(common::clober).collect(),
            "lighter" => rec["books"].as_array().expect("книги").iter().map(common::lighter).collect(),
            _ => rec["markets"].as_array().expect("рынки").iter().map(|m| common::mangrove(&rec, m)).collect(),
        };
        let pid = c["pool_id"].as_str().expect("poolId").trim_start_matches("0x").to_string();
        let book = books.iter().find(|b| format!("{:064x}", U256::from_be_slice(arb::venues::bsc_dex::quote::levels_pricing::pool_id(b).as_slice())) == pid.to_lowercase() && b.side(tin).is_some()).expect("книга случая");
        let ours = quote(book, tin, true, amount).expect("расчёт");
        assert_eq!(ours.fill.received, got, "{}: выход модуля ≠ расчёту", c["name"]);
    }
}
