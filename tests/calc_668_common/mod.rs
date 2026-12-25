//! Файл: tests/calc_668_common/mod.rs
//! Что делает: общее для тестов расчёта кругов решения 668 — рынок записи BSC (tests/data/routes_2026-10-29) с настройками вселенной,
//! проход в потоке счёта, сравнение прибыльных сигналов.
//! Условное: цена пула WBNB — USDT V2 сдвигается (shift), чтобы на записи были прибыльные круги.
//! Кто вызывает: tests/cycle_calc_668.rs, tests/cycle_memo_668.rs. От чего зависит: tests/route_common.
#![allow(dead_code)]

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::route_common::*;
use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, PoolState, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::cycle_scan_uni::{self, UniSignal};
use arb::venues::bsc_dex::quote::{cpu, cycle_tally};

pub const GWEI: u64 = 1_000_000_000;

/// Сдвиг цены пула WBNB — USDT V2: резерв token0 × `pct` / 100.
pub fn shift(p: &Parts, pct: u64) {
    let edit = |e: &mut Entry| {
        let PoolState::V2 { reserve0, .. } = &mut e.pool.state else { panic!("пул записи не V2") };
        *reserve0 = *reserve0 * U256::from(pct) / U256::from(100);
    };
    p.registry.update(&PoolRef::Contract(WBNB_USDT_V2), edit).expect("пул в реестре");
}

pub async fn market(shifts: &[u64]) -> Parts {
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
pub async fn pass(p: &Parts, gas: u64) -> (Vec<UniSignal>, Value) {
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
pub fn good(v: &[UniSignal]) -> Vec<(String, [Decimal; 3])> {
    let one = |s: &UniSignal| {
        let way: Vec<Address> = s.sig.hops.iter().map(|h| h.token_in).collect();
        let pools: Vec<String> = s.sig.hops.iter().map(|h| format!("{:?}", h.pool)).collect();
        (format!("{way:?} {pools:?}"), [s.sig.input, s.sig.gross_profit, s.sig.net_profit.unwrap()])
    };
    let mut out: Vec<_> = v.iter().filter(|s| s.usd.is_some_and(|u| u > Decimal::ZERO)).map(one).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Точность счёта без нового поиска входа.
const EXACT: Decimal = Decimal::from_parts(1, 0, 0, false, 6);
/// Точность поиска входа (cycle_opt.rs TIGHT), см. near.
pub const TIGHT: Decimal = Decimal::from_parts(1, 0, 0, false, 4);

/// Те же сигналы: вход мог искаться только одинаково.
pub fn same(what: &str, a: &[UniSignal], b: &[UniSignal]) {
    compare(what, a, b, EXACT);
}

/// Те же сигналы с точностью поиска входа. Круг, чьи пулы не менялись, берётся из памяти со входом, найденным при прежнем
/// потолке; проход без памяти ищет от нового (курс базы сдвинулся). У круга WBNB — CAKE — BTCB лучший вход упирается в край
/// записанных тиков — дальше обмен не исполним, — и поиск подходит к краю на TIGHT входа. Обе величины пересчитаны по записи
/// отдельно: вход 0,0149647646 и 0,0149645727 при крае 0,0149651460, прибыль 13998,06 и 13997,98. Прибыль вогнута по входу,
/// поэтому и её недобор не больше TIGHT.
pub fn near(what: &str, a: &[UniSignal], b: &[UniSignal]) {
    compare(what, a, b, TIGHT);
}

fn compare(what: &str, a: &[UniSignal], b: &[UniSignal], part: Decimal) {
    let (a, b) = (good(a), good(b));
    assert!(!a.is_empty() && a.len() == b.len(), "{what}: прибыльных {} и {}", a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x.0, y.0, "{what}: другой круг");
        // Прибыль после газа — в долях прибыли до газа: газ от входа не зависит.
        let of = [y.1[0], y.1[1], y.1[1]];
        let close = (0..3).all(|i| (x.1[i] - y.1[i]).abs() <= of[i].abs() * part);
        assert!(close, "{what}: {:?} против {:?}", x.1, y.1);
    }
}
