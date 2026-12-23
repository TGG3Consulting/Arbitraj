//! Файл: tests/books_common/scene.rs
//! Что делает: решение 585 ч. 4 (группа 1) — книга LevelBook из ответов записи сцены (tools/arbitrum_record/
//! books_scene.py: чтения книги теми же вызовами, что у загрузчиков бота) и ответы вызовов по имени. Числа — из записи.
//! Кто вызывает: tests/arbitrum_books_scene.rs. От чего зависит: mod.rs (big, a), arb::...::quote::{levels_fill, levels_tick}.
use alloy_primitives::{Address, U256};
use arb::core::types::book_levels::{Level, LevelBook, Rule};
use arb::venues::bsc_dex::quote::levels_fill::clober_level;
use arb::venues::bsc_dex::quote::levels_tick::inbound_up;
use serde_json::Value;

use super::{a, big};

/// Слово `i` ответа вызова.
pub fn word(call: &Value, i: usize) -> U256 {
    let h = call["data"].as_str().expect("ответ");
    U256::from_str_radix(&h[2 + 64 * i..66 + 64 * i], 16).expect("слово")
}

/// Динамический массив (слово смещения `head`) из элементов по `k` слов.
pub fn list(call: &Value, head: usize, k: usize) -> Vec<Vec<U256>> {
    let at = word(call, head).to::<usize>() / 32;
    let n = word(call, at).to::<usize>();
    (0..n).map(|i| (0..k).map(|j| word(call, at + 1 + i * k + j)).collect()).collect()
}

/// Вызовы случая с именем `name` (read, quoter, swap, balance, after). Паника — узел записи не ответил.
pub fn calls<'a>(case: &'a Value, name: &str) -> Vec<&'a Value> {
    let got = case["node1"].as_array().expect("узел записи не ответил");
    let names = case["names"].as_array().expect("имена");
    names.iter().zip(got).filter(|(n, _)| n.as_str() == Some(name)).map(|(_, c)| c).collect()
}

fn plain(out_avail: U256, in_full: U256) -> Level {
    Level { out_avail, in_full, gas: 0, tick: 0, raw: 0, price: U256::ZERO }
}

/// Книга сцены `s` из чтений `r` (до или после обмена).
pub fn book(s: &Value, r: &[&Value]) -> LevelBook {
    let (x, y) = (a(&s["a"]), a(&s["b"]));
    let tokens = if x < y { [x, y] } else { [y, x] };
    let at = |t: Address| usize::from(tokens[1] == t);
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    let rule = match s["which"].as_str().expect("вид") {
        "clober" => {
            let quote = at(a(&s["quote"]));
            let dec = |t: Address| s["decimals"][format!("{t:#x}")].as_u64().expect("decimals");
            let comp = tokens.map(|t| U256::from(10u8).pow(U256::from(18 - dec(t))));
            let taker_fee = s["taker_fee"].as_u64().expect("комиссия") as u32;
            let rule = Rule::Clober { quote, quote_unit: big(&s["quote_unit"]), comp, taker_fee };
            for (l, pair) in s["levels"].as_array().expect("уровни").iter().zip(r[4..].chunks(2)) {
                let (bid, raw) = (l[0].as_u64() == Some(1), word(pair[0], 0).to::<u64>());
                if raw > 0 {
                    let side = if bid { 1 - quote } else { quote };
                    sides[side].push(clober_level(&rule, !bid, raw, word(pair[1], 0)).expect("уровень"));
                }
            }
            // Порядок исполнения: asks — от низкой цены, bids — от высокой.
            sides[quote].sort_by_key(|l| l.price);
            sides[1 - quote].sort_by_key(|l| std::cmp::Reverse(l.price));
            rule
        }
        "mangrove" => {
            let mut fee_bps = [0; 2];
            for i in 0..2 {
                fee_bps[i] = word(r[1 + i], 1).to::<u32>();
                for (o, d) in list(r[3 + i], 2, 4).iter().zip(list(r[3 + i], 3, 4)) {
                    let tick = alloy_primitives::I256::from_raw(o[2]).as_i32();
                    let gas = (d[1] + d[2] * U256::from(1000u16)).to::<u64>();
                    sides[i].push(Level { gas, tick, ..plain(o[3], inbound_up(tick, o[3]).expect("тик")) });
                }
            }
            Rule::Mangrove { tick_spacing: U256::from(1u8), max_offers: s["max_offers"].as_u64().expect("предел") as u32, fee_bps }
        }
        _ => {
            let base = at(a(&s["base"]));
            let (a0, a1, ask) = (list(r[0], 2, 1), list(r[0], 3, 1), list(r[0], 4, 1));
            for ((x, y), ask) in a0.iter().zip(&a1).zip(&ask) {
                if ask[0].is_zero() { sides[base].push(plain(y[0], x[0])) } else { sides[1 - base].push(plain(x[0], y[0])) }
            }
            Rule::Lighter { base, size_tick: big(&s["size_tick"]), price_mult: big(&s["price_mult"]), book_id: 0 }
        }
    };
    LevelBook { market: a(&s["market"]), tokens, sides, rule }
}
