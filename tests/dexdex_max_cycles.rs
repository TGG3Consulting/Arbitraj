//! Файл: tests/dexdex_max_cycles.rs
//! Что делает: суд С-8-3 (Г2 review-8) — предел dex_dex.max_cycles у пути вселенной — на КАЖДУЮ базу, как у прежнего
//! пути (quote/cycle_scan.rs — лучшие по курсу круга на базу; quote/cycle_wait.rs due), а не на все базы вместе.
//! На НАСТОЯЩИХ записях шести пулов BSC двух блоков (tests/data/routes_2026-10-29 и routes_2026-10-30; route_common),
//! экземпляр с биржами (вселенная засеяна рыночным реестром), базы USDT, WBNB, CAKE, dex_dex.max_cycles = 1:
//! круги сигналов вселенной ⊇ кругов сигналов прежнего пути (круг — канонический ключ ядра без базы, И8).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, pools::graph, quote::{cycle_scan, cycle_scan_uni,
//! cycle_view}}, arb::core::cycle_state.

mod route_common;

use std::collections::BTreeSet;
use std::io::Write;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::quote::cycle::CycleSignal;
use arb::venues::bsc_dex::quote::{cycle_scan, cycle_scan_uni, cycle_view};
use route_common::*;

const GAS: u64 = 1_000_000_000;

/// Монета с нулевыми налогами. Ошибок нет.
fn coin(t: Address, ticker: &str) -> CoinCheck {
    CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: Asset { chain: None, ticker: ticker.into(), contract: Some(t) },
        taxes: CheckState::Known(TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO }),
        source: "проверка налогов (запись route_common)".into(),
        checked_at: Some(Utc::now()),
        wait: None,
    }
}

/// Рынок записи `dir`, базы USDT, WBNB, CAKE, max_cycles = 1. Ошибок нет.
async fn market(dir: &str) -> Parts {
    let p = parts_from(dir).await;
    let bases: Vec<String> = [USDT, WBNB, CAKE].iter().map(|b| format!("{b:#x}")).collect();
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!(bases)),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(1)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(10)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        p.checks.set_coin(coin(t, n));
    }
    p.ctx.settings.set("size.refine_steps", Scope::Global, Some(json!(20)), "тест").await.unwrap();
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p
}

/// Ключ круга сигнала (база не входит). Ошибок нет.
fn circle(s: &CycleSignal) -> String {
    arb::core::cycle_state::key(&cycle_view::to_dex_cycle(&VenueId("bsc_dex".into()), s))
}

#[tokio::test]
async fn max_cycles_per_base_like_old_path() {
    for dir in ["tests/data/routes_2026-10-29", "tests/data/routes_2026-10-30"] {
        let p = market(dir).await;
        let mut q = p.quoting();
        q.plan_gas = Some(U256::from(GAS));
        let old: BTreeSet<String> = cycle_scan::scan(&q, U256::from(GAS)).await.expect("прежний проход").iter().map(circle).collect();
        let u = p.universe();
        let mut qu = p.quoting_of(&u, false);
        qu.plan_gas = Some(U256::from(GAS));
        let got = cycle_scan_uni::scan(&qu, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
        let new: BTreeSet<String> = got.iter().map(|s| circle(&s.sig)).collect();
        let lost: Vec<&String> = old.difference(&new).collect();
        let _ = writeln!(std::io::stderr(), "dexdex_max_cycles: {dir} прежний {} вселенная {} пропало {}", old.len(), new.len(), lost.len());
        assert!(!old.is_empty(), "{dir}: прежний путь без сигналов — сравнивать нечего");
        assert!(lost.is_empty(), "{dir}: max_cycles = 1 — вселенная беднее прежнего пути: {lost:?}");
    }
}
