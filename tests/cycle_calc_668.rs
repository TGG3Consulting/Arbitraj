//! Файл: tests/cycle_calc_668.rs
//! Что проверяет: решение 668, часть 2 — расчёт кругов прохода вселенной на записи пулов BSC tests/data/routes_2026-10-29:
//! - газ стал другим, пулы прежние — круги берутся из памяти, и сигналы те же, что у полного расчёта с этим газом;
//! - пул круга изменился — из памяти он не берётся: сигналы те же, что у прохода без памяти на том же рынке;
//! - расчёт в потоках (dex_dex.runtime_threads) даёт те же сигналы, что подряд; время каждой части — в итоге прохода;
//! - dex_dex.max_cycles_memory — на базу: при памяти в один круг остаётся лучший круг каждой базы.
//!
//! Условное: цена пула WBNB — USDT V2 сдвинута на 3 %, чтобы на записи были прибыльные круги.
//! Кто вызывает: cargo test (итог прохода общий на процесс — проходы идут одним тестом). От чего зависит: tests/route_common.

mod route_common;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, PoolState, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::cycle_scan_uni::{self, UniSignal};
use arb::venues::bsc_dex::quote::cycle_wait::{BaseSet, Events, Memory};
use arb::venues::bsc_dex::quote::{cpu, cycle_tally};
use route_common::*;

const GWEI: u64 = 1_000_000_000;

/// Сдвиг цены пула WBNB — USDT V2: резерв token0 × `pct` / 100.
fn shift(p: &Parts, pct: u64) {
    let edit = |e: &mut Entry| {
        let PoolState::V2 { reserve0, .. } = &mut e.pool.state else { panic!("пул записи не V2") };
        *reserve0 = *reserve0 * U256::from(pct) / U256::from(100);
    };
    p.registry.update(&PoolRef::Contract(WBNB_USDT_V2), edit).expect("пул в реестре");
}

async fn market(shifts: &[u64]) -> Parts {
    let p = parts().await;
    let bases = [USDT, WBNB, CAKE].map(|t| format!("{t:#x}"));
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!(bases)),
        ("dex_dex.max_cycle_len", json!(3)),
        ("dex_dex.max_cycles", json!(50)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(1000)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
        ("money.max_per_trade_usd", json!(1000)),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    p.ctx.settings.set("size.refine_steps", Scope::Global, Some(json!(30)), "тест").await.unwrap();
    let zero = Decimal::ZERO;
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        p.checks.set_coin(CoinCheck {
            venue: VenueId("bsc_dex".into()),
            asset: Asset { chain: None, ticker: n.into(), contract: Some(t) },
            taxes: CheckState::Known(TokenTaxes { buy_pct: zero, sell_pct: zero, transfer_pct: zero }),
            source: "проверка налогов (запись route_common)".into(),
            checked_at: Some(Utc::now()),
            wait: None,
        });
    }
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    shifts.iter().for_each(|x| shift(&p, *x));
    p
}

/// Проход вселенной в потоке счёта, как у площадки. Возвращает: сигналы и части прохода из итога.
async fn pass(p: &Parts, gas: u64) -> (Vec<UniSignal>, Value) {
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let (u, gas) = (p.universe(), U256::from(gas));
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(gas);
    let work = async move { cycle_scan_uni::scan(&q, gas, &u.scan, &u.changed).await };
    let got = cpu::run(&p.ctx, Box::pin(work)).await.expect("проход вселенной");
    let line = cycle_tally::last("bsc_dex").pop().expect("итог прохода");
    println!("{}", line.0);
    (got, line.1["parts"].clone())
}

/// Прибыльные сигналы: круг с базы; вход, прибыль до и после газа.
fn good(v: &[UniSignal]) -> Vec<(String, [Decimal; 3])> {
    let one = |s: &UniSignal| {
        let way: Vec<Address> = s.sig.hops.iter().map(|h| h.token_in).collect();
        let pools: Vec<String> = s.sig.hops.iter().map(|h| format!("{:?}", h.pool)).collect();
        (format!("{way:?} {pools:?}"), [s.sig.input, s.sig.gross_profit, s.sig.net_profit.unwrap()])
    };
    let mut out: Vec<_> = v.iter().filter(|s| s.usd.is_some_and(|u| u > Decimal::ZERO)).map(one).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn same(what: &str, a: &[UniSignal], b: &[UniSignal]) {
    let (a, b) = (good(a), good(b));
    assert!(!a.is_empty() && a.len() == b.len(), "{what}: прибыльных {} и {}", a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x.0, y.0, "{what}: другой круг");
        let near = x.1.iter().zip(&y.1).all(|(m, n)| (m - n).abs() <= n.abs() / Decimal::from(1_000_000));
        assert!(near, "{what}: {:?} против {:?}", x.1, y.1);
    }
}

#[tokio::test]
async fn known_circles_equal_the_full_calculation() {
    let p = market(&[103]).await;
    let (first, t) = pass(&p, GWEI).await;
    assert_eq!((t["known"].as_u64(), t["threads"].as_u64()), (Some(0), Some(0)), "{t}");
    assert!(["graph", "find", "names", "held", "gate", "lenders", "calc"].iter().all(|k| t[*k].is_u64()), "{t}");

    // Газ вдвое дороже, пулы те же.
    let (known, t) = pass(&p, 2 * GWEI).await;
    assert!(t["known"].as_u64() >= Some(1), "из памяти ничего не взято: {t}");
    let (full, _) = pass(&market(&[103]).await, 2 * GWEI).await;
    same("другой газ", &known, &full);
    assert!(good(&known).iter().zip(&good(&first)).all(|(a, b)| a.1[2] < b.1[2]), "газ дороже, а прибыль не меньше");

    // Пул изменился.
    shift(&p, 101);
    let (moved, _) = pass(&p, 2 * GWEI).await;
    let (full, _) = pass(&market(&[103, 101]).await, 2 * GWEI).await;
    same("пул изменился", &moved, &full);

    // В потоках.
    let other = market(&[103]).await;
    other.ctx.settings.set("dex_dex.runtime_threads", Scope::Global, Some(json!(2)), "тест").await.unwrap();
    let (many, t) = pass(&other, GWEI).await;
    assert!(t["threads"].as_u64() >= Some(1), "потоков не было: {t}");
    same("потоки", &many, &first);
}

/// Круги записи: USDT — CAKE в двух пулах и CAKE — BTCB — WBNB. Лучший у USDT — первый, у BTCB — второй.
#[test]
fn memory_cap_is_per_base() {
    let one = |a: Address, t: Address| (PoolRef::Contract(a), t);
    let mut m = Memory::default();
    m.found(vec![1], vec![one(CAKE_USDT_PCS, USDT), one(CAKE_USDT_UNI, CAKE)], 1.02, true);
    m.found(vec![2], vec![one(CAKE_BTCB_UNI, CAKE), one(BTCB_WBNB_PCS, BTCB), one(CAKE_WBNB_PCS, WBNB)], 1.01, true);
    let b = BaseSet { listed: [USDT, BTCB].into(), loan: false };
    let got = m.due(&Events::default(), (1, 1), &b);
    assert_eq!((got.len(), m.kept.len()), (2, 2), "память в один круг на базу оставила меньше круга на базу");
}
