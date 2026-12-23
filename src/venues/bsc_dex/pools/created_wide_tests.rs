//! Файл: venues/bsc_dex/pools/created_wide_tests.rs
//! Что делает: проверка пропуска событий создания в created.rs::relevant по форме события (created_wide.rs):
//! событие без токенов в topics проходит по topic0; у Carbon/Metric монета в topics[3] находится; чужое событие V2
//! без монеты подписки отсекается. Логи собраны по подписям из ABI (topic0 = SIGNATURE_HASH), данные пустые —
//! проверяется только фильтр topics, разбор данных — в created_log.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: created.rs, created_wide.rs, carbon.rs, abi_v2v3.rs.

use std::collections::HashSet;

use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, B256};
use serde_json::json;

use super::super::created::relevant;

/// Лог в формате eth_subscribe("logs"): адрес источника, topics, пустые данные.
fn log(topics: &[B256]) -> String {
    json!({
        "address": format!("{:#x}", Address::repeat_byte(0x11)),
        "topics": topics.iter().map(|t| format!("{t:#x}")).collect::<Vec<_>>(),
        "data": "0x",
        "blockNumber": "0x1",
        "transactionHash": format!("{:#x}", B256::repeat_byte(0x22)),
        "transactionIndex": "0x0",
        "blockHash": format!("{:#x}", B256::repeat_byte(0x33)),
        "logIndex": "0x0",
        "removed": false
    })
    .to_string()
}

fn coin() -> B256 {
    B256::left_padding_from(Address::repeat_byte(0x44).as_slice())
}

#[test]
fn wide_events_pass_by_topic0() {
    let mine: HashSet<B256> = [coin()].into_iter().collect();
    for t0 in super::topics() {
        assert!(relevant(&log(&[t0]), &mine), "{t0:#x}");
    }
}

#[test]
fn shifted_token_in_topic3_found() {
    let mine: HashSet<B256> = [coin()].into_iter().collect();
    let t0 = super::super::carbon::ICarbon::PairCreated::SIGNATURE_HASH;
    let other = B256::left_padding_from(Address::repeat_byte(0x55).as_slice());
    assert!(relevant(&log(&[t0, B256::ZERO, other, coin()]), &mine));
}

#[test]
fn foreign_v2_pair_dropped() {
    let mine: HashSet<B256> = [coin()].into_iter().collect();
    let t0 = super::super::abi_v2v3::IV2Factory::PairCreated::SIGNATURE_HASH;
    let a = B256::left_padding_from(Address::repeat_byte(0x55).as_slice());
    let b = B256::left_padding_from(Address::repeat_byte(0x66).as_slice());
    assert!(!relevant(&log(&[t0, a, b]), &mine));
}
