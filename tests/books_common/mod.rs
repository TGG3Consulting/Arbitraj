//! Файл: tests/books_common/mod.rs
//! Что делает: решение 585 ч. 4 (группа 1, запись R2) — общее для тестов книг ончейн: последняя запись
//! tests/data/arbitrum_books_<вид>_*/book.json (tools/arbitrum_record/books.py) и сборка LevelBook из неё тем же
//! правилом, что загрузчики pools/{clober_v1, lighter_v1, mangrove}.rs (числа — из записи, без моков).
//! Кто вызывает: tests/arbitrum_books_{clober,lighter,mangrove,sim}.rs.
#![allow(dead_code)]
use std::path::PathBuf;

use alloy_primitives::{Address, U256};
use arb::core::types::book_levels::{Level, LevelBook, Rule};
use serde_json::Value;

/// Последняя по имени папка tests/data с префиксом `prefix`, файл `name`. Паника — записи нет.
pub fn read(prefix: &str, name: &str) -> Value {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(prefix)))
        .collect();
    dirs.sort();
    let dir = dirs.pop().expect("нет записи: tools/arbitrum_record/books.py");
    serde_json::from_str(&std::fs::read_to_string(dir.join(name)).expect(name)).expect("json")
}

/// Целое записи: число JSON или строка (books.py пишет целые больше 2^53 строкой).
pub fn big(v: &Value) -> U256 {
    v.to_string().trim_matches('"').parse().expect("число")
}

pub fn a(v: &Value) -> Address {
    v.as_str().expect("адрес").parse().expect("адрес")
}

fn lvl(out_avail: U256, in_full: U256) -> Level {
    Level { out_avail, in_full, gas: 0, tick: 0, raw: 0, price: U256::ZERO }
}

/// Книга Clober рынка записи (уровни [индекс, raw, цена]; правило — Rule::Clober).
pub fn clober(m: &Value) -> LevelBook {
    let (q, b) = (a(&m["quote"]), a(&m["base"]));
    let tokens = if q < b { [q, b] } else { [b, q] };
    let qi = usize::from(tokens[1] == q);
    let qu = big(&m["quote_unit"]);
    let comp = tokens.map(|t| U256::from(10u8).pow(U256::from(18 - m["decimals"][format!("{t:#x}")].as_u64().expect("decimals"))));
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    for (input, key) in [(qi, "asks"), (1 - qi, "bids")] {
        for l in m[key].as_array().expect("уровни") {
            let (raw, price) = (l[1].as_u64().expect("raw"), big(&l[2]));
            let cash = U256::from(raw) * qu;
            let num = cash * U256::from(10u64).pow(U256::from(18u8)) * comp[qi];
            let den = comp[1 - qi] * price;
            let (inp, out) = if input == qi { (cash, num / den) } else { (num.div_ceil(den), cash) };
            sides[input].push(Level { raw, price, ..lvl(out, inp) });
        }
    }
    let rule = Rule::Clober { quote: qi, quote_unit: qu, comp, taker_fee: m["taker_fee"].as_u64().expect("fee") as u32 };
    LevelBook { market: a(&m["market"]), tokens, sides, rule }
}

/// Книга Lighter записи (заявки [id, владелец, amount0, amount1, ask]).
pub fn lighter(b: &Value) -> LevelBook {
    let (t0, t1) = (a(&b["token0"]), a(&b["token1"]));
    let tokens = if t0 < t1 { [t0, t1] } else { [t1, t0] };
    let base = usize::from(tokens[1] == t0);
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    for o in b["orders"].as_array().expect("заявки") {
        let (a0, a1) = (big(&o[2]), big(&o[3]));
        if a0.is_zero() || a1.is_zero() {
            continue;
        }
        if o[4].as_u64() == Some(1) { sides[1 - base].push(lvl(a0, a1)) } else { sides[base].push(lvl(a1, a0)) }
    }
    let rule = Rule::Lighter { base, size_tick: big(&b["size_tick"]), price_mult: big(&b["price_mult"]), book_id: b["id"].as_u64().expect("id") as u8 };
    LevelBook { market: a(&b["book"]), tokens, sides, rule }
}

/// Книга Mangrove рынка записи (офферы [id, тик, gives, gasreq, kilo_gasbase]; local[1] — fee, глобальное [6] —
/// maxRecursionDepth).
pub fn mangrove(rec: &Value, m: &Value) -> LevelBook {
    use arb::venues::bsc_dex::quote::levels_tick::inbound_up;
    let (x, y) = (a(&m["tkn0"]), a(&m["tkn1"]));
    let tokens = if x < y { [x, y] } else { [y, x] };
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    let mut fee_bps = [0u32; 2];
    for s in m["sides"].as_array().expect("стороны") {
        let i = usize::from(a(&s["inbound"]) == tokens[1]);
        fee_bps[i] = s["local"][1].as_u64().expect("fee") as u32;
        for o in s["offers"].as_array().expect("офферы") {
            let tick = o[1].as_i64().expect("тик") as i32;
            let gives = big(&o[2]);
            let gas = o[3].as_u64().expect("gasreq") + o[4].as_u64().expect("gasbase") * 1000;
            sides[i].push(Level { out_avail: gives, in_full: inbound_up(tick, gives).expect("тик"), gas, tick, raw: 0, price: U256::ZERO });
        }
    }
    let rule = Rule::Mangrove { tick_spacing: big(&m["tick_spacing"]), max_offers: rec["global"][6].as_u64().expect("depth") as u32, fee_bps };
    LevelBook { market: a(&rec["core"]), tokens, sides, rule }
}
