//! Файл: tests/cycle_cap_rate_664.rs
//! Что проверяет: проход кругов DEX ↔ DEX по вселенной при потолке 1 000 000 USD на записанных пулах BSC (tests/data/routes_2026-10-29):
//! - решение 664: газ в базе WBNB — по курсу на входе сигнала: он равен газу в BNB с точностью до 1 % и при потолке 100, и при
//!   1 000 000. До правки курс брался на миллионе, где пул WBNB — USDT просаживается, и газ в базе завышался;
//! - решение 665: потолок круга — пара «DEX ↔ DEX», иначе площадка DEX, как прежде;
//! - решение 667: потолок займа — dex_dex.loan_max_usd площадки, не задана — потолок круга; потолок кругов за свои деньги прежний.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::quote::{cycle_scan_uni, cycle_bases_gate}.

mod route_common;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Asset, CheckState, CoinCheck, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::quote::cycle_bases_gate::{cap_usd, loan_usd};
use arb::venues::bsc_dex::quote::cycle_scan_uni::{self, UniSignal};
use route_common::*;

const GAS: u64 = 1_000_000_000;
const CAP: &str = "money.max_per_trade_usd";

/// Монета с нулевыми налогами.
fn coin(t: Address, ticker: &str) -> CoinCheck {
    let zero = Decimal::ZERO;
    CoinCheck {
        venue: VenueId("bsc_dex".into()),
        asset: Asset { chain: None, ticker: ticker.into(), contract: Some(t) },
        taxes: CheckState::Known(TokenTaxes { buy_pct: zero, sell_pct: zero, transfer_pct: zero }),
        source: "проверка налогов (запись route_common)".into(),
        checked_at: Some(Utc::now()),
        wait: None,
    }
}

async fn set(p: &Parts, name: &str, scope: Scope, v: Option<Value>) {
    p.ctx.settings.set(name, scope, v, "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Рынок записи: база режима кошелька — только WBNB, потолок круга — `cap` на паре «DEX ↔ DEX», у площадки — 50.
async fn market(cap: u32) -> Parts {
    let p = parts().await;
    let wbnb = format!("{WBNB:#x}");
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!([wbnb.clone()])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(50)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(1000)),
        ("dex.native_wrapped", json!(wbnb)),
        (CAP, json!(50)),
    ] {
        set(&p, n, Scope::Venue("bsc_dex".into()), Some(v)).await;
    }
    set(&p, CAP, Scope::VenueDir("dex_dex".into()), Some(json!(cap))).await;
    set(&p, "size.refine_steps", Scope::Global, Some(json!(30))).await;
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        p.checks.set_coin(coin(t, n));
    }
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p
}

/// Проход вселенной.
async fn scan(p: &Parts) -> Vec<UniSignal> {
    let u = p.universe();
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(U256::from(GAS));
    cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной")
}

#[tokio::test]
async fn gas_is_priced_at_the_signal_input_not_at_the_ceiling() {
    for cap in [100, 1_000_000] {
        let got = scan(&market(cap).await).await;
        assert!(!got.is_empty(), "потолок {cap}: сигналов нет — проверять нечего");
        for s in got.iter().map(|s| &s.sig) {
            assert_eq!(s.base, WBNB);
            let cost = s.bnb_cost_in_base.expect("газ в базе");
            let off = (cost / s.bnb_cost - Decimal::ONE).abs();
            assert!(off < Decimal::new(1, 2), "потолок {cap}, вход {}: газ {} BNB — {cost} WBNB", s.input, s.bnb_cost);
            assert_eq!(s.net_profit, Some(s.gross_profit - cost));
        }
    }
}

#[tokio::test]
async fn circle_ceiling_is_the_pair_then_the_venue() {
    let p = market(1_000_000).await;
    assert_eq!(cap_usd(&p.ctx).unwrap(), Decimal::from(1_000_000));
    set(&p, CAP, Scope::VenueDir("dex_dex".into()), None).await;
    assert_eq!(cap_usd(&p.ctx).unwrap(), Decimal::from(50));
    set(&p, CAP, Scope::Venue("bsc_dex".into()), None).await;
    assert_eq!(cap_usd(&p.ctx).unwrap_err().setting.as_deref(), Some(CAP));
}

#[tokio::test]
async fn loan_ceiling_is_its_own_and_leaves_wallet_circles_alone() {
    const LOAN: &str = "dex_dex.loan_max_usd";
    let p = market(1_000_000).await;
    set(&p, CAP, Scope::VenueDir("dex_dex".into()), None).await;
    let own = cap_usd(&p.ctx).unwrap();
    assert_eq!((own, loan_usd(&p.ctx, own)), (Decimal::from(50), Decimal::from(50)));
    let before: Vec<Decimal> = scan(&p).await.iter().map(|s| s.sig.input).collect();
    set(&p, LOAN, Scope::Venue("bsc_dex".into()), Some(json!(1_000_000))).await;
    assert_eq!((cap_usd(&p.ctx).unwrap(), loan_usd(&p.ctx, own)), (own, Decimal::from(1_000_000)));
    let q = market(1_000_000).await;
    set(&q, CAP, Scope::VenueDir("dex_dex".into()), None).await;
    set(&q, LOAN, Scope::Venue("bsc_dex".into()), Some(json!(1_000_000))).await;
    let after: Vec<Decimal> = scan(&q).await.iter().map(|s| s.sig.input).collect();
    assert!(!before.is_empty());
    assert_eq!(before, after, "круги за свои деньги прочитали потолок займа");
}
