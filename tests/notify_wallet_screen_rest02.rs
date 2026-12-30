//! Файл: tests/notify_wallet_screen_rest02.rs
//! Что делает: аудит rest_02, п. 3 — экран кошелька DEX чата «Управление» (notify/ctl/balances.rs wallet) показывает
//! кошелёк на КАЖДОЙ площадке DEX: строка площадки, газ сети (dex.gas_ticker) и расчётная монета площадки
//! (venue.quote_asset); сбой одной площадки — её строка с причиной, остальные показаны.
//! Только рендер (ответы кошелька собраны вручную — запросов к площадкам здесь нет).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::notify::ctl::balances, arb::core::balances_view::WalletView.

use std::time::Instant;

use arb::core::balances_view::WalletView;
use arb::core::types::VenueId;
use arb::notify::ctl::balances::wallet;
use rust_decimal::Decimal;

fn view(venue: &str, gas: Option<&str>, quote: &str, g: i64, q: i64) -> WalletView {
    WalletView {
        wallet: "w1".into(),
        venue: venue.into(),
        gas: gas.map(Into::into),
        at: chrono::Utc::now(),
        got: Instant::now(),
        bnb: Some(Decimal::new(g, 3)),
        usdt: Some(Decimal::new(q, 0)),
        quote: Some(quote.into()),
        deals: vec![],
        error: None,
    }
}

#[test]
fn wallet_screen_lists_every_dex_with_its_tickers() {
    let list = vec![
        (
            VenueId("bsc_dex".into()),
            Ok(view("bsc_dex", Some("BNB"), "USDT", 12, 40)),
        ),
        (
            VenueId("base_dex".into()),
            Ok(view("base_dex", Some("ETH"), "USDC", 3, 25)),
        ),
        (
            VenueId("eth_dex".into()),
            Err("адаптер площадки не получен".to_string()),
        ),
    ];
    let s = wallet(&list, "w1", "Основной");
    let t = &s.text;
    // id площадки, не человеческое имя: «DEX» у bsc_dex не отличает сети.
    assert!(t.contains("bsc_dex — на"), "{t}");
    assert!(t.contains("BNB: 0.012"), "{t}");
    assert!(t.contains("USDT: 40"), "{t}");
    assert!(t.contains("ETH: 0.003"), "{t}");
    assert!(t.contains("USDC: 25"), "{t}");
    assert!(t.contains("адаптер площадки не получен"), "{t}");
    assert!(!t.contains("BNB: 0.003"), "газ Base не подписан BNB: {t}");
}
