//! Файл: venues/bsc_dex/venue_scan_tests.rs (модуль venue_scan::venue_scan_tests, только тесты)
//! Что делает: решение 638 — площадка без закреплённого контракта (dex.settlement_contract не задана): якорь вселенной
//! приходит только из монет рынка, а рынок подписался ПОСЛЕ подключения пулов. Настоящий uni_cycles дозасевает токены до
//! проверки готовности и будит владельца фонового графа, который на «нет якоря» снял слежение, — снимок появляется.
//! До 638 дозасев стоял после готовности: она ждала якоря, а якорь — её, и снимка не было никогда.
//!
//! Кто вызывает: cargo test --lib.
//! От чего зависит: venue_scan.rs, pools/{universe_pools, graph_owner}.rs, settings_epoch.rs (tests::ctx).
//! Настройки: пишет тест (площадка bsc_dex).

use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::{Address, address};
use serde_json::json;
use tokio::sync::mpsc;

use crate::core::types::Asset;
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::BscDex;
use crate::venues::bsc_dex::parts::Parts;
use crate::venues::bsc_dex::pools::universe_pools;
use crate::venues::bsc_dex::settings_epoch::tests::ctx;

const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");

fn coin(ticker: &str) -> Asset {
    Asset { chain: None, ticker: ticker.into(), contract: Some(USDT) }
}

#[tokio::test]
async fn market_anchor_reaches_universe_before_readiness() {
    let c = ctx("scan-638").await;
    for (n, v) in [
        ("venue.quote_asset", json!("USDT")),
        ("dex_dex.enabled", json!(true)),
        ("dex.graph_background", json!(true)),
        ("dex.min_pool_liquidity_usd", json!(1)),
        ("dex.depth_band_pct", json!(5)),
        ("dex.depth_hysteresis_pct", json!(0)),
        ("dex.route_max_pools_per_edge", json!(5)),
    ] {
        c.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    let v = BscDex::of(Parts::new(c)); // засев рынком (572, 638); бот собран без него (решение 693)
    let u = v.p.universe();
    // Пул с USDT подключён раньше подписки рынка: токен безымянный.
    u.tokens.learn(&[coin(&format!("{USDT:#x}"))]);
    let (out, _events) = mpsc::channel(64);
    let _pools = universe_pools::build(&v.p, &u, out, None);
    u.running.store(true, Ordering::Release);
    let bg = u.reg.graph_cache().bg().clone();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(bg.load().is_none() && bg.why_none().is_some(), "сцена: без якоря графа нет");
    // Рынок подписался.
    v.p.tokens.set(&[coin("USDT")]);
    v.p.tokens.remember_decimals(USDT, 18);
    assert!(v.uni_cycles().await.is_none(), "enum_* не заданы — прежний путь");
    assert_eq!(u.tokens.usdt(&v.p.ctx).unwrap(), USDT);
    for _ in 0..500 {
        if bg.load().is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("владелец графа не проснулся: {:?}", bg.why_none());
}
