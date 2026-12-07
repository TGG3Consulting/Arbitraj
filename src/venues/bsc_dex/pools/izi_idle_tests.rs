//! Тест izi_idle.rs (решение 500, Р21 п. 2) на ЗАПИСАННЫХ данных tests/data/izi_2026-11-15/probe.json: пара пула
//! iziswap-bsc 0x1ce3…29ac (tokenX USDT, tokenY WBNB) и точка лесенки — записанный полный ответ квотера (amountIn →
//! probe_out). Пустая сторона — сторона, где первая сумма дала край (записанные края quoteIzi_raw_edges). sqrtPrice
//! пула в записи нет — берётся 1 << 96 «инициализирован» и 0 «не инициализирован», как в tests/bsc_dex_izi_live.rs.

use alloy_primitives::{Address, U256};

use super::idle;
use crate::core::types::LadderPoint;
use crate::venues::bsc_dex::pools::load_izi;

const PROBE: &str = include_str!("../../../../tests/data/izi_2026-11-15/probe.json");

#[test]
fn recorded_empty_ladders_skip_by_rule() {
    let probe: serde_json::Value = serde_json::from_str(PROBE).unwrap();
    let pool = &probe["pools"][0];
    let x: Address = pool["tokenX"].as_str().unwrap().parse().unwrap();
    let y: Address = pool["tokenY"].as_str().unwrap().parse().unwrap();
    let a = &probe["quoteIzi_raw"][0];
    let point = LadderPoint {
        amount_in: a["amountIn"].as_str().unwrap().parse().unwrap(),
        amount_out: a["probe_out"].as_str().unwrap().parse().unwrap(),
    };
    let sqrt = U256::from(1u8) << 96;
    let st =
        |q: Vec<LadderPoint>, b: Vec<LadderPoint>, s: U256| load_izi::state((x, y), y, s, q, b);
    // Обе пусты — пропуск и у пула «только ликвидность».
    assert!(idle(&st(vec![], vec![], sqrt), true, true));
    assert!(idle(&st(vec![], vec![], sqrt), false, true));
    // Одна пуста — только в полной подписке.
    assert!(idle(&st(vec![point], vec![], sqrt), false, true));
    assert!(!idle(&st(vec![point], vec![], sqrt), true, true));
    // Обе непусты — читается каждым блоком.
    assert!(!idle(&st(vec![point], vec![point], sqrt), false, true));
    // Не инициализирован или недостоверен — как раньше.
    assert!(!idle(&st(vec![], vec![], U256::ZERO), false, true));
    assert!(!idle(&st(vec![], vec![], sqrt), false, false));
}
