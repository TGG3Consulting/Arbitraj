//! Файл: tests/cross_common/live.rs
//! Что делает: ядро с адаптером DEX на пулах записи, идущая сделка BTCB, итог её продажи и события пулов (решение 594).
//! Кто вызывает: tests/ride_cross_594.rs, tests/ride_cross_tail_594.rs.
//! От чего зависит: tests/route_common, tests/cross_common, arb::core, arb::venues::bsc_dex, настоящая SQLite.

use std::sync::Arc;

use alloy_primitives::{Address, B256};
use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::deps::Deps;
use arb::core::types::{
    ChainTx, Direction, SendMethod, Side, TradeRequest, TradeResult, TradeStatus, TxOutcome,
    VenueId,
};
use arb::core::{coin_ride, ledger};
use arb::gateway::contract::VenueKind;
use arb::gateway::events::MarketEvent;
use arb::gateway::registry::Registry;
use arb::notify::dispatch::Notifier;
use arb::settings::value::Scope;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::parts::Parts;
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::broadcast;

use super::{asset, d, entry, route};
use crate::route_common::{self, BTCB};

pub fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

pub fn dir(ticker: &str, contract: Address, a: &str, b: &str) -> Direction {
    Direction {
        asset: asset(ticker, contract),
        buy_on: v(a),
        sell_on: v(b),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    }
}

/// Ядро с адаптером DEX на пулах записи; bingx, mexc — биржи (без сети и ключей).
pub async fn start(name: &str) -> (Core, Parts) {
    let p = route_common::parts().await;
    let dir = std::env::temp_dir().join(format!("arb-594-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (changes, _) = broadcast::channel(64);
    let core = Core::start(Deps {
        gw: Registry::new(),
        settings: p.ctx.settings.clone(),
        journal: p.ctx.journal.clone(),
        notifier: Notifier {
            http: reqwest::Client::new(),
            settings: p.ctx.settings.clone(),
            vault: p.ctx.vault.clone(),
            journal: p.ctx.journal.clone(),
        },
        db: p.ctx.journal.db().clone(),
        changes,
        buffer: 64,
        data_dir: dir,
    })
    .await;
    *core.inner.kinds.write().unwrap() = vec![
        (v("bingx"), VenueKind::Cex),
        (v("mexc"), VenueKind::Cex),
        (v("bsc_dex"), VenueKind::Dex),
    ];
    // У адаптера свои пулы: смена настроек ядра пересобирает подписку площадки и её реестр.
    let dex = BscDex::of(route_common::parts().await);
    core.inner.deps.gw.register(Arc::new(dex)).await;
    (core, p)
}

/// Сделка BTCB → DEX на шаге «перевод» с маршрутом продажи в плане; учтена и на пути.
pub async fn boarded(core: &Core, p: &Parts, id: &str, qty: &str, pools: &[Address]) -> Deal {
    let dd = dir("BTCB", BTCB, "bingx", "bsc_dex");
    let plan = json!({"sell_quote": {"route": serde_json::to_value(route(p, pools)).unwrap()}});
    let mut x = Deal::new(id.into(), dd, plan, Decimal::ONE);
    x.step = Step::Transfer;
    x.qty = d(qty);
    coin_ride::admit(core, &x.direction).unwrap();
    ledger::save(core, &x).await;
    coin_ride::board(core, &x.direction, id, None);
    x
}

pub async fn step(core: &Core, x: &mut Deal, s: Step) {
    x.step = s;
    ledger::save(core, x).await;
}

/// Итог ордера продажи всей сделки: блок известен или нет.
pub fn sale(p: &Parts, x: &Deal, pools: &[Address], block: Option<u64>) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: v("bsc_dex"),
            asset: x.direction.asset.clone(),
            side: Side::Sell,
            qty: x.qty,
            worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
            deal_id: x.id.clone(),
            route: Some(route(p, pools)),
            exit_position: true,
            remeasure: None,
            cash: arb::core::types::Cash::Base,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: x.qty,
        avg_price: Decimal::ONE,
        fees: vec![],
        venue_ref: x.id.clone(),
        chain: Some(ChainTx {
            hash: B256::ZERO,
            nonce: 0,
            channels: vec![],
            method: SendMethod::Single,
            outcome: TxOutcome::Included,
            block,
            gas_used: None,
            gas_bnb: None,
            tip_bnb: None,
            cancel_hash: None,
            cancel_gas_bnb: None,
            approve_gas_bnb: None,
            tip_hash: None,
            tip_gas_bnb: None,
        }),
        finished_at: Utc::now(),
        executor: None,
    }
}

/// Пул записи приходит в память ядра на блоке `block` (как событие площадки).
pub fn pool_event(core: &Core, p: &Parts, a: Address, block: u64) {
    let mut x = entry(p, a).pool;
    x.block = block;
    x.received_at = Utc::now();
    core.inner.market.write().unwrap().apply(MarketEvent::Pool(x));
}

pub async fn stale(p: &Parts, ms: Option<u64>) {
    let s = Scope::Venue("bsc_dex".into());
    let store = &p.ctx.settings;
    store.set("feed.stale_after_ms", s, ms.map(|x| json!(x)), "тест").await.unwrap();
}
