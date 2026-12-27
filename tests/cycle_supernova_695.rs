//! Файл: tests/cycle_supernova_695.rs
//! Что проверяет: решение 695 — круг DEX ↔ DEX с пулом Supernova доходит от прохода вселенной (quote/cycle_scan_uni.rs scan) до
//! исполнимого сигнала, и этот пул в нём — последний шаг: плагин после обмена может обменять в других пулах, а своих шагов уже нет.
//! Прежний запрет («В цикле Nami может изменить ликвидность другой ноги») отвергал любой такой круг. Без такого пула поворот прежний.
//!
//! Записано: шесть пулов BSC (tests/data/routes_2026-10-29), настройки Supernova (config/first_run_dex.json). Условное: пул CAKE — USDT
//! записи объявлен пулом Supernova с теми же ценой, ликвидностью, тиками и комиссией; у пары WBNB — USDT остаток USDT на 6 % больше — разница
//! цен, на которой круг прибылен.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, quote::cycle_scan_uni}.

mod route_common;

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, PoolState, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::ticks::TickMap;
use arb::venues::bsc_dex::quote::cycle_scan_uni::{self, UniSignal};
use route_common::*;

const KIND: &str = "algebra_integral_supernova";
const GAS: u64 = 1_000_000_000;
const POOL: PoolRef = PoolRef::Contract(CAKE_USDT_PCS);

/// Тот же пул записи видом Supernova: карта Algebra Integral — по сырым тикам, поэтому слова пересчитаны на шаг 1.
fn supernova(v3: &Entry) -> Entry {
    let PoolState::V3 { sqrt_price_x96, liquidity, tick } = v3.pool.state else { panic!("не V3") };
    let mut e = base(KIND, None, CAKE_USDT_PCS, CAKE, USDT);
    e.pool.state = PoolState::Algebra { sqrt_price_x96, tick, liquidity, fee: 2500, fee_otz: None };
    let map = v3.ticks.clone().expect("тики записи");
    let step = i16::try_from(map.spacing).unwrap();
    let words = (map.words.0 * step, (map.words.1 + 1) * step - 1);
    e.ticks = Some(TickMap { spacing: 1, ticks: map.ticks, words });
    e
}

/// Рынок записи с разницей цен; `nova` — пул CAKE — USDT стоит видом Supernova.
async fn market(nova: bool) -> Parts {
    let p = parts().await;
    let all: Value = serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    let row = all.as_array().unwrap().iter().find(|x| x["id"] == "supernova-cl").expect("профиль Supernova");
    let dex = row["settings"].as_object().unwrap().iter().map(|(n, v)| (n.clone(), Scope::Dex(KIND.into()), v.clone()));
    let bases = json!([format!("{USDT:#x}"), format!("{WBNB:#x}"), format!("{CAKE:#x}")]);
    let own = [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", bases),
        ("dex_dex.max_cycle_len", json!(3)),
        ("dex_dex.max_cycles", json!(50)),
        ("dex_dex.probe_input_base", json!("1")),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(1000)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
    ];
    let own = own.into_iter().map(|(n, v)| (n.to_string(), Scope::Venue("bsc_dex".into()), v));
    let more = [
        ("dex.pool_enabled".to_string(), Scope::Dex(KIND.into()), json!(true)),
        ("size.refine_steps".to_string(), Scope::Global, json!(20)),
    ];
    for (n, s, v) in dex.chain(own).chain(more) {
        p.ctx.settings.set(&n, s, Some(v), "тест").await.unwrap_or_else(|e| panic!("{n}: {e:?}"));
    }
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        let zero = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
        p.checks.set_coin(CoinCheck {
            venue: VenueId("bsc_dex".into()), asset: Asset { chain: None, ticker: n.into(), contract: Some(t) },
            taxes: CheckState::Known(zero), source: "запись route_common".into(), checked_at: Some(chrono::Utc::now()), wait: None,
        });
    }
    let mut pair = p.registry.get(&PoolRef::Contract(WBNB_USDT_V2)).unwrap();
    let first = pair.pool.token0 == USDT;
    let PoolState::V2 { reserve0, reserve1 } = &mut pair.pool.state else { panic!("не V2") };
    let usdt = if first { reserve0 } else { reserve1 };
    *usdt = *usdt * U256::from(106) / U256::from(100);
    p.registry.put(pair);
    if nova {
        let e = supernova(&p.registry.get(&POOL).unwrap());
        p.registry.put(e);
    }
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    p
}

/// Прибыльные сигналы прохода, где есть пул CAKE — USDT.
async fn through(p: &Parts) -> Vec<UniSignal> {
    let u = p.universe();
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(U256::from(GAS));
    let all = cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
    let seen: Vec<_> = all.iter().map(|s| (s.usd, s.sig.executable, s.sig.exec_note.clone(), s.sig.hops.len())).collect();
    let got: Vec<UniSignal> =
        all.into_iter().filter(|s| s.usd.is_some_and(|u| u > Decimal::ZERO) && s.sig.hops.iter().any(|h| h.pool == POOL)).collect();
    assert!(!got.is_empty(), "сцена: прибыльного круга через пул нет — {seen:?}");
    got
}

#[tokio::test]
async fn a_circle_with_supernova_is_executable_and_ends_with_it() {
    let p = market(true).await;
    assert!(p.registry.get(&POOL).unwrap().family.id == KIND, "пул не Supernova");
    for s in through(&p).await {
        assert!(s.sig.executable, "круг не исполним: {:?}", s.sig.exec_note);
        assert_eq!(s.sig.hops.last().unwrap().pool, POOL, "Supernova не последним шагом: {:?}", s.sig.hops);
        assert_eq!(s.sig.base, s.sig.hops[0].token_in, "база — начало поворота");
    }
}

/// Тот же пул обычным видом: круг тот же и тоже прибылен — отличие только в повороте.
#[tokio::test]
async fn the_same_circle_without_supernova_is_found_too() {
    assert!(through(&market(false).await).await.iter().all(|s| s.sig.executable));
}
