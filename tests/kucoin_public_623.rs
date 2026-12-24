//! Файл: tests/kucoin_public_623.rs
//! Что делает: адаптер KuCoin на публичной записи 24.12.2026 (tests/data/cex_public_2026-12-24, решение 623):
//! кадры сделок /market/match.
//! Вынесено из tests/kucoin_real_data.rs. Моков нет.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::kucoin, tests/cex_public_common.

mod cex_public_common;

use arb::core::types::TapView;
use arb::gateway::tap::{TapData, TapStream};
use arb::venues::kucoin::tap_decode;

#[test]
fn recorded_match_decode() {
    let t = cex_public_common::read("kucoin_match.jsonl").expect("запись сделок");
    for l in t.lines() {
        let dec = tap_decode::decode(TapStream::Trades, &TapData::Text(l.to_string())).unwrap();
        let TapView::Trades(list) = dec.view else {
            panic!("не сделка")
        };
        assert!(!list[0].id.is_empty() && list[0].time_ms > 0);
    }
}
