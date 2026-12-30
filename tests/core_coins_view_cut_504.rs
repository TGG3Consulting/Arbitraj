//! Файл: tests/core_coins_view_cut_504.rs
//! Что делает: решение 507 — строка монеты экрана «Монеты» (core/coins_view.rs row) над вырезкой рынка
//! (core/coins_view_cut.rs cut, берётся под одним rd(market)) равна строке над полным рынком — для каждой монеты.
//! Рынок — шесть пулов записи tests/data/routes_2026-10-29 (route_common: CAKE-USDT ×2, CAKE-WBNB, WBNB-USDT, CAKE-BTCB,
//! BTCB-WBNB), поданные событиями MarketEvent::Pool, как поток тика. Площадка DEX bsc_dex: расчётная монета USDT,
//! промежуточные WBNB и BTCB — в строке CAKE пулы всех трёх пар. Настоящее хранилище настроек (SQLite во временной
//! папке) — pool_admission читает его, как в работе.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{coins_view, coins_view_cut, market_state, registry}, tests/route_common. Моков нет.

mod route_common;

use std::collections::HashMap;

use alloy_primitives::Address;
use tokio::sync::broadcast;

use arb::core::coins_view::{RowCtx, others, row};
use arb::core::coins_view_cut::cut;
use arb::core::market_state::MarketState;
use arb::core::registry::{CoinEntry, Presence};
use arb::core::registry_build::Networks;
use arb::core::types::{Asset, VenueId};
use arb::gateway::events::MarketEvent;
use arb::settings::store::Store;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use route_common::{BTCB, CAKE, USDT, WBNB};

fn dex() -> VenueId {
    VenueId("bsc_dex".into())
}

/// Монета с присутствием на DEX (info None — признак DEX в row).
fn coin(ticker: &str, a: Address) -> CoinEntry {
    CoinEntry {
        asset: Asset {
            chain: None,
            ticker: ticker.into(),
            contract: Some(a),
        },
        presence: vec![Presence {
            venue: dex(),
            ticker: ticker.into(),
            network: None,
            can_receive: true,
            can_send: true,
            can_buy: true,
            can_sell: true,
            excluded: vec![],
            info: None,
            via: None,
            more: vec![],
            base_off: vec![],
        }],
        block: None,
        problem: None,
        wait: None,
        cex_cex: None,
        cex_cex_off: vec![],
        cex_cex_deny: vec![],
    }
}

async fn store() -> Store {
    let d = std::env::temp_dir().join(format!("arb-coins-cut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    Store::load(db, changes, journal).await.unwrap()
}

#[tokio::test]
async fn row_over_cut_equals_row_over_full_market() {
    let parts = route_common::parts().await;
    let mut market = MarketState::default();
    for e in parts.registry.all() {
        let _ = market.apply(MarketEvent::Pool(e.pool.clone()));
    }
    let s = store().await;
    let nets = Networks::default();
    let settle = HashMap::from([(dex(), (USDT, "USDT".to_string()))]);
    let mids = HashMap::from([(dex(), vec![WBNB, BTCB])]);
    let pairs = others(&settle, &mids);
    let coins = [coin("CAKE", CAKE), coin("WBNB", WBNB), coin("BTCB", BTCB)];
    let part = cut(&market, coins.iter(), &pairs);
    let ctx = |m| RowCtx {
        market: m,
        settle: settle.clone(),
        mids: mids.clone(),
        s: &s,
        nets: &nets,
        chains: HashMap::new(),
    };
    let (full, small) = (ctx(&market), ctx(&part));
    for c in &coins {
        let (a, b) = (row(c, &full), row(c, &small));
        assert_eq!(a, b, "строка {} над вырезкой отличается", c.asset.ticker);
    }
    // Вырезка не пустая: у CAKE пулы всех пар записи (USDT ×2, WBNB, BTCB).
    let cake = row(&coins[0], &small);
    assert_eq!(cake["pools"].as_array().unwrap().len(), 4, "{cake}");
}
