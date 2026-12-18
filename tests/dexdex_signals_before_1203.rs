//! Файл: tests/dexdex_signals_before_1203.rs
//! Что делает: этап 8 релиза DEX ↔ DEX (18.12.2026; К15а, проект 4.1.5) — «до» регресса сигналов DEX ↔ DEX живого BSC
//! на коде decisions-1203 (ветка claude/release-1218-before, только этот тест): прежний путь (quote/cycle_scan.rs scan
//! по рыночному реестру) на записях шести пулов BSC tests/data/routes_2026-10-29 и routes_2026-10-30 и на переходе
//! блока 10-29 → 10-30 — те же настройки, что tests/dexdex_signals_before_after.rs релиза. Таблица — строки
//! «dexdex_before_1203:» прямой записью в stderr (видна в логе CI): круг, базы, чистая прибыль в USD (net_profit × курс
//! базы cycle_cost.rs rates, вход dex_dex.probe_input_base = 100 базы).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, quote::{cycle, cycle_cost, cycle_scan}}.

mod route_common;

use std::collections::BTreeMap;
use std::io::Write;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, TokenTaxes, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::cycle::CycleSignal;
use arb::venues::bsc_dex::quote::{cycle_cost, cycle_scan};
use route_common::*;

/// Круг → база → чистая прибыль сигнала в USD (None — не переведена).
type Table = BTreeMap<String, BTreeMap<String, Option<Decimal>>>;

const GAS: u64 = 1_000_000_000;

/// Имя токена или пула записи. Ошибок нет.
fn name(a: Address) -> String {
    let all = [
        (CAKE, "CAKE"), (USDT, "USDT"), (BTCB, "BTCB"), (WBNB, "WBNB"), (CAKE_USDT_PCS, "CAKE-USDT.pcs3"),
        (CAKE_USDT_UNI, "CAKE-USDT.uni3"), (CAKE_WBNB_PCS, "CAKE-WBNB.pcs3"), (WBNB_USDT_V2, "WBNB-USDT.v2"),
        (CAKE_BTCB_UNI, "CAKE-BTCB.uni3"), (BTCB_WBNB_PCS, "BTCB-WBNB.pcs3"),
    ];
    all.iter().find(|(x, _)| *x == a).map_or_else(|| format!("{a:#x}"), |(_, n)| n.to_string())
}

/// Круг сигнала без базы: наименьший поворот «токен -[пул]-> … -> токен». Ошибок нет.
fn circle(s: &CycleSignal) -> String {
    let pool = |r: &PoolRef| if let PoolRef::Contract(a) = r { name(*a) } else { format!("{r:?}") };
    let steps: Vec<(String, String)> = s.hops.iter().map(|h| (name(h.token_in), pool(&h.pool))).collect();
    let n = steps.len();
    let turn = |k: usize| (0..n).map(|j| format!("{} -[{}]-> ", steps[(k + j) % n].0, steps[(k + j) % n].1)).collect::<String>();
    (0..n).map(|k| turn(k) + &steps[k].0).min().unwrap_or_default()
}

/// Монета с нулевыми налогами (итог проверки). Ошибок нет.
fn coin(t: Address, ticker: &str) -> CoinCheck {
    let taxes = CheckState::Known(TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO });
    let asset = Asset { chain: None, ticker: ticker.into(), contract: Some(t) };
    CoinCheck { venue: VenueId("bsc_dex".into()), asset, taxes, source: "запись route_common".into(), checked_at: Some(Utc::now()), wait: None }
}

/// Рынок записи `dir` с настройками циклов (как tests/dexdex_enum.rs market). Ошибок нет.
async fn market(dir: &str) -> Parts {
    let p = parts_from(dir).await;
    let wbnb = format!("{WBNB:#x}");
    for (n, v) in [
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.base_tokens", json!([format!("{USDT:#x}"), wbnb.clone(), format!("{CAKE:#x}")])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(50)),
        ("dex_dex.probe_input_base", json!(100)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(wbnb)),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    for (t, n) in [(USDT, "USDT"), (WBNB, "WBNB"), (BTCB, "BTCB")] {
        p.checks.set_coin(coin(t, n));
    }
    p.ctx.settings.set("size.refine_steps", Scope::Global, Some(json!(20)), "тест").await.unwrap();
    executor(&p, "0x00000000000000000000000000000000000000ee").await;
    p
}

/// Прежний путь (рыночный реестр): прибыль в USD — net_profit × курс базы (cycle_cost.rs rates). Ошибок нет.
async fn before(p: &Parts) -> Table {
    let mut q = p.quoting();
    q.plan_gas = Some(U256::from(GAS));
    let mut t = Table::new();
    for s in cycle_scan::scan(&q, U256::from(GAS)).await.expect("прежний проход") {
        let rate = cycle_cost::rates(&q, s.base).await.expect("курс базы").base_usdt;
        t.entry(circle(&s)).or_default().insert(name(s.base), s.net_profit.map(|v| v * rate));
    }
    t
}

/// Печать таблицы. Ошибок нет (паника — пусто).
fn print(tag: &str, b: &Table) {
    let mut err = std::io::stderr();
    for (c, m) in b {
        let row = m.iter().map(|(k, v)| format!("{k} {:?} USD", v.map(|x| x.round_dp(4)))).collect::<Vec<_>>().join(", ");
        let _ = writeln!(err, "dexdex_before_1203: {tag} | {c} | прежний: {row}");
    }
    let _ = writeln!(err, "dexdex_before_1203: {tag} итог: кругов прежний {}", b.len());
    assert!(!b.is_empty(), "{tag}: прежний путь не нашёл сигналов");
}

#[tokio::test]
async fn live_bsc_signals_before_on_decisions_1203() {
    for (tag, dir) in [("10-29", "tests/data/routes_2026-10-29"), ("10-30", "tests/data/routes_2026-10-30")] {
        let p = market(dir).await;
        print(tag, &before(&p).await);
    }
    // Переход блока 10-29 → 10-30 на одном экземпляре (записанные состояния 10-30 тех же шести пулов).
    let p = market("tests/data/routes_2026-10-29").await;
    let _ = before(&p).await;
    let next = parts_from("tests/data/routes_2026-10-30").await;
    next.registry.snapshot().into_iter().for_each(|e| p.registry.put((*e).clone()));
    print("10-29→10-30", &before(&p).await);
}
