//! Файл: venues/bsc_dex/quote/gas_manual_tests.rs
//! Что делает: тест условия вопроса «Продать?» (решение 497 M1, spec-Q §2.17 п. 9) на записанной цене газа: отмена
//! 0x857881d9… nonce 5473 по 140 492 800 wei (tests/data/bsc_queue_incident_2026-12-04/txs.jsonl). Потолки 10 и 15 gwei
//! — вопроса нет (нужная цена ниже); «потолок не задан» — вызывающий (GasPrice::wei) условие не проверяет вовсе.
//! Записи inclusion.csv в репозитории нет — взята цена из записи инцидента.
//! Кто вызывает: cargo test.
//! От чего зависит: quote/gas.rs (manual_over).

use alloy_primitives::U256;

use super::manual_over;

#[test]
fn recorded_price_below_caps() {
    let need = U256::from(140_492_800u64);
    let gwei = U256::from(1_000_000_000u64);
    assert!(!manual_over(need, U256::from(10u64) * gwei));
    assert!(!manual_over(need, U256::from(15u64) * gwei));
    // Нужная цена выше потолка — вопрос (потолок ниже записанной цены на 1 wei).
    assert!(manual_over(need, need - U256::from(1u8)));
}
