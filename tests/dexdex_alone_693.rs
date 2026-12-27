//! Файл: tests/dexdex_alone_693.rs
//! Что проверяет: решение 693 — круги DEX ↔ DEX от биржевой части не зависят (Parts.alone, так собран бот):
//! - вселенная не видит ни пулов, ни монет, ни итогов проверок рынка; своя копия пула не меняется вслед за рыночной; retain вселенной
//!   память процесса пулов рынка не стирает;
//! - запросы рынка на узле службу кругов не держат, очередь узла у кругов своя;
//! - вселенная не готова — причина, а не круги по рынку;
//! - решение 701: адаптер бота сообщает ядру, что круги — на своих пулах;
//! - биржи включены, подписки рынка нет: сеанс вселенной её не ждёт и поднимается на своей голове.
//!
//! Данные: пулы рынка — запись BSC (tests/data/routes_2026-10-29). Узла нет.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common.

mod route_common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alloy_primitives::{Bytes, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;
use tokio::sync::{Mutex, Notify, mpsc};

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, PoolState, TokenTaxes, VenueId};
use arb::gateway::contract::{Venue, VenueKind};
use arb::gateway::urgency::{self, Urgency};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::node::pace;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{prefetch_memo, universe_live};
use arb::venues::bsc_dex::universe_link::cex_configured;
use route_common::*;

/// Рынок записи и круги без него.
async fn alone() -> Parts {
    let mut p = parts().await;
    p.alone = true;
    p
}

#[tokio::test]
async fn the_universe_sees_nothing_of_the_market() {
    let p = alone().await;
    let r = PoolRef::Contract(WBNB_USDT_V2);
    let zero = Decimal::ZERO;
    p.checks.set_coin(CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: Asset { chain: None, ticker: "WBNB".into(), contract: Some(WBNB) },
        taxes: CheckState::Known(TokenTaxes { buy_pct: zero, sell_pct: zero, transfer_pct: zero }),
        source: "тест".into(),
        checked_at: Some(Utc::now()),
        wait: None,
    });
    let u = p.universe();
    assert!(p.registry.get(&r).is_some() && !p.tokens.all().is_empty() && p.checks.coin(&WBNB).is_some(), "сцена: рынок пуст");
    assert!(u.reg.get(&r).is_none() && u.reg.entry(&r).is_none() && !u.reg.contains(&r));
    assert!(u.reg.snapshot_all().is_empty() && u.reg.follow(&mut HashMap::new()).is_empty());
    assert!(u.tokens.all().is_empty() && u.checks.coin(&WBNB).is_none());

    // Свой пул и рыночный с тем же адресом живут порознь.
    u.reg.put(p.registry.get(&r).unwrap());
    let shift = |s: &mut PoolState| {
        let PoolState::V2 { reserve0, .. } = s else { panic!("пул записи не V2") };
        *reserve0 += U256::from(1);
    };
    p.registry.update(&r, |e| shift(&mut e.pool.state)).unwrap();
    let state = |s: &PoolState| format!("{s:?}");
    assert_ne!(state(&u.reg.get(&r).unwrap().pool.state), state(&p.registry.get(&r).unwrap().pool.state));
    assert!(!u.reg.is_peer(&r));
    assert_eq!(u.reg.snapshot_all().len(), 1);

    let v = VenueId("bsc_dex".into());
    let call = vec![(WBNB_USDT_V2, Bytes::from_static(&[1, 2, 3, 4]))];
    prefetch_memo::put(&v, &r, call.clone());
    u.reg.retain(|_| false);
    assert_eq!(prefetch_memo::get(&v, &r), call, "вселенная стёрла память пула рынка");
}

#[tokio::test]
async fn market_requests_do_not_hold_the_circles() {
    let p = alone().await;
    p.ctx.settings.set("bsc.node_http_rps", Scope::Venue("bsc_dex".into()), Some(json!(1000)), "тест").await.unwrap();
    p.ctx.settings.set("dex_dex.universe_rps", Scope::Venue("bsc_dex".into()), Some(json!(1000)), "тест").await.unwrap();
    // У рынка на узле 400 проверок, и меньше не становится.
    p.ctx.urgent.store(400, Ordering::Release);
    let (service, trade) = (p.service_ctx(), p.trade_ctx());
    let ask = urgency::scope(Urgency::Background, pace::run(&service, 10, || async { Ok(()) }));
    tokio::time::timeout(Duration::from_secs(2), ask).await.expect("служба кругов ждёт рынок").unwrap();
    // Своей сделке круга служба уступает по-прежнему.
    assert!(Arc::ptr_eq(&service.urgent, &trade.urgent) && !Arc::ptr_eq(&trade.urgent, &p.ctx.urgent));
    let before = p.ctx.pace.rate();
    urgency::scope(Urgency::Trade, pace::run(&trade, 1, || async { Ok(()) })).await.unwrap();
    assert_eq!(p.ctx.pace.rate(), before, "сделка круга взяла место в очереди рынка");
    assert_eq!(p.universe().pace.rate(), 1000.0);
}

#[tokio::test]
async fn circles_never_fall_back_to_the_market() {
    let p = alone().await;
    let _ = p.universe();
    let why = p.cycle_q().err().expect("круги пошли по рынку").message;
    assert!(why.contains("вселенная DEX ↔ DEX не готова") && !why.contains("прежний путь"), "{why}");
    assert!(parts().await.cycle_q().is_ok(), "сцена: у прежней сборки — по рынку");
}

/// Решение 701: по этому признаку ядро не будит круги событиями пулов рынка (core/cycle_watch.rs, core/tick.rs).
#[tokio::test]
async fn the_bot_tells_the_core_that_circles_live_on_their_own_pools() {
    assert!(BscDex::new(ctx().await).cycles_on_own_pools(), "так собран бот");
    assert!(!BscDex::of(parts().await).cycles_on_own_pools(), "прежняя сборка — круги по рынку");
}

#[tokio::test]
async fn the_session_does_not_wait_for_the_market() {
    let mut p = Parts::new(ctx().await);
    p.alone = true;
    let s = &p.ctx.settings;
    s.venue_kinds().set([("bingx".to_string(), VenueKind::Cex), ("bsc_dex".to_string(), VenueKind::Dex)]);
    s.set("venue.enabled", Scope::Venue("bingx".into()), Some(json!(true)), "тест").await.unwrap();
    let a = s.accounts();
    a.add("w1", "Основной", "wallet.w1.key", "wallet:w1", "тест").await.unwrap();
    a.map_set("bingx", Some("w1"), "тест").await.unwrap();
    assert_eq!(cex_configured(&p.ctx), Some(true));
    let u = p.universe();
    let (tx, rx) = mpsc::channel(8);
    let found = Arc::new(Mutex::new(rx));
    let task = tokio::spawn(universe_live::run(p.clone(), u.clone(), Arc::new(Notify::new()), (found, tx), Default::default(), 1));
    for _ in 0..100 {
        if u.own.load(Ordering::Acquire) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(u.own.load(Ordering::Acquire), "сеанс не поднялся на своей голове: {:?}", u.status().reason);
    assert!(!u.status().shared_head);
    task.abort();
}
