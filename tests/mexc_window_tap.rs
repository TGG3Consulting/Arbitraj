//! Файл: tests/mexc_window_tap.rs
//! Что делает: разбор кадров окна MEXC (решение 125) на живой записи — когда она появится. Документация MEXC даёт
//! пример сделок только JSON-представлением protobuf (Trade Streams), а не байтами кадра, поэтому тест без записи не
//! пишется (CLAUDE.md: тесты — только на реальных данных); что записать — tests/README.md.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::mexc::tap, arb::gateway::tap.

mod cex_public_common;

use arb::core::types::TapView;
use arb::gateway::tap::{TapData, TapStream};
use arb::venues::mexc::tap::decode;

/// Строки файла: hex двоичного кадра (как поле «h» файла окна).
fn frames(path: &str) -> Vec<Vec<u8>> {
    cex_public_common::read(path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| hex::decode(l.trim()).unwrap())
        .collect()
}

/// mexc_deals.hex — кадры канала spot@public.aggre.deals.v3.api.pb@10ms@<SYMBOL>.
#[test]
fn recorded_deals_decode() {
    for b in frames("mexc_deals.hex") {
        let r = decode(TapStream::Trades, &TapData::Binary(b)).unwrap();
        let TapView::Trades(t) = r.view else {
            panic!("сделки")
        };
        assert!(
            !t.is_empty()
                && t.iter()
                    .all(|x| !x.id.is_empty() && (x.taker == "buy" || x.taker == "sell"))
        );
        assert!(r.exchange_ms.is_some(), "sendTime обёртки");
    }
}

/// mexc_depth.hex — кадры канала spot@public.limit.depth.v3.api.pb@<SYMBOL>@20.
#[test]
fn recorded_depth_decode() {
    for b in frames("mexc_depth.hex") {
        let r = decode(TapStream::Book, &TapData::Binary(b)).unwrap();
        assert!(matches!(r.view, TapView::Book { ref asks, .. } if !asks.is_empty()));
    }
}
