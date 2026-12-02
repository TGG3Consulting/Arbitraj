//! Файл: tests/core_card_chain_rest02.rs
//! Что делает: аудит rest_02, пп. 5 и 10 — текст карточки сигнала (core/card_text.rs): у адреса монеты — сеть монеты
//! (Card.chain), суммы стакана биржи и глубины пула — в расчётной монете своей площадки (Card.quotes,
//! venue.quote_asset), бюджет и прибыль — в валюте учёта. Карточка собрана вручную (рендер, площадок нет).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{card, card_book, card_text}.

use std::collections::BTreeMap;
use std::str::FromStr;

use arb::core::card::{Card, PoolSide};
use arb::core::card_book::BookSide;
use arb::core::card_text::text;
use arb::core::types::{PoolKind, Side};
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn card(chain: Option<&str>) -> Card {
    Card {
        dry: false,
        ticker: "USDT".into(),
        buy_ticker: "USDT".into(),
        sell_ticker: "USDT".into(),
        contract: Some("0xdac17f958d2ee523a2206206994597c13d831ec7".into()),
        chain: chain.map(Into::into),
        quotes: BTreeMap::from([
            ("bingx".to_string(), "USDT".to_string()),
            ("base_dex".to_string(), "USDC".to_string()),
        ]),
        buy_on: "bingx".into(),
        sell_on: "base_dex".into(),
        qty: d("10"),
        buy_avg: d("1"),
        sell_qty: d("10"),
        sell_avg: d("1.01"),
        budget: Some(d("10")),
        profit_usd: d("0.05"),
        profit_pct: d("0.5"),
        books: vec![BookSide {
            venue: "bingx".into(),
            side: Side::Buy,
            best: Some(d("1")),
            band_pct: Some(d("1")),
            usd_in_band: Some(d("500")),
            qty_in_band: Some(d("500")),
            levels: 20,
            beyond: false,
            error: None,
        }],
        pools: vec![PoolSide {
            venue: "base_dex".into(),
            pool: "0x01".into(),
            family: "uniswap_v3@base".into(),
            kind: PoolKind::V3,
            side: Side::Sell,
            depth_usd: Some(d("700")),
            band_pct: Some(d("1")),
            deep: true,
            full: true,
            block: 1,
            error: None,
        }],
        route: None,
        signal_route: None,
        max: Err("не посчитано".into()),
        links: vec![],
    }
}

#[test]
fn card_text_names_chain_and_quote_of_each_venue() {
    let t = text(&card(Some("base")));
    assert!(
        t.contains("0xdac17f958d2ee523a2206206994597c13d831ec7 (сеть base)"),
        "{t}"
    );
    assert!(t.contains("500 USDT"), "стакан BingX — в USDT: {t}");
    assert!(t.contains("700 USDC"), "пул Base — в USDC: {t}");
    assert!(!t.contains("700 USDT"), "{t}");
    let t = text(&card(None));
    assert!(t.contains("(сеть не определена)"), "{t}");
}

#[test]
fn quantities_name_each_market_unit() {
    let mut c = card(Some("bsc"));
    c.buy_ticker = "1000CAT".into();
    c.sell_ticker = "CAT".into();
    c.qty = d("2");
    c.sell_qty = d("2000");
    let text = text(&c);
    assert!(text.contains("Купить 2 1000CAT по"), "{text}");
    assert!(text.contains("продать 2000 CAT по"), "{text}");
}
