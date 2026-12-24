//! Файл: tests/universe_select_wait_639.rs
//! Что делает: решение 639 (639-1, 639-2) — отбор проверок вселенной не теряет круги, которым не хватает только проверки
//! (пулы tests/data/routes_2026-10-29, настоящие отбор, проход cycle_scan_uni::scan и задача отбора):
//! - лучший круг плохой, ниже него — круг через пул с неизмеренным крючком группы B: сторона ждёт, круг в отборе и в памяти
//!   ждущих; крючок измерен — круг годный; рыночная оценка (окружение без признака вселенной) по-прежнему отказывает;
//! - проход нашёл круг через несверенный пул вне отбора — пул в наборе проверок через dex.verify_retry_s (1 с), а не через
//!   dex.quoter_check_s (900 с), и второй раз этот круг отбор не будит;
//! - оба пула «база — dex_dex.proceeds_token» в отборе, хотя место в отборе одно.
//!
//! Условное: крючок приписан пулу V3 записи (в ней крючков нет), газ прохода.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, pools, quote}.

mod route_common;

use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use arb::core::types::{Asset, CheckState, HookGroup, HookImpact, HookInfo, PoolCheck, PoolRef, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{graph, universe_pools, universe_select, universe_select_wait};
use arb::venues::bsc_dex::quote::{cycle_grade, cycle_scan_uni};
use arb::venues::bsc_dex::tokens_universe;
use route_common::*;

const GAS: u64 = 1_000_000_000;
const DIR: &str = "tests/data/routes_2026-10-29";

/// Настройки кругов: база USDT, одно место на базу; `more` — ещё настройки площадки.
async fn tune(p: &Parts, more: &[(&str, Value)]) {
    let base = [
        ("dex_dex.enabled", json!(true)),
        ("dex.settlement_contract", json!(format!("{USDT:#x}"))),
        ("dex_dex.base_tokens", json!([format!("{USDT:#x}")])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(1)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(10)),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
    ];
    for (n, v) in base.iter().chain(more) {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v.clone()), "тест").await.unwrap();
    }
}

async fn scan(p: &Parts) {
    let u = p.universe();
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(U256::from(GAS));
    cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
}

fn hook(p: &Parts, r: &PoolRef) {
    let info = HookInfo {
        address: Address::repeat_byte(0xb0),
        group: HookGroup::B,
        dynamic_fee: false,
        before_swap: true,
        after_swap: true,
        before_swap_returns_delta: false,
        after_swap_returns_delta: false,
        raw_bits: 0xc0,
    };
    p.registry.update(r, |e| e.pool.hooks = Some(info)).unwrap();
}

/// Замер крючка пула: влияние 0,1 % на обе стороны.
fn measured(p: &Parts, r: &PoolRef) {
    let pct = Decimal::new(1, 1);
    let (buy, sell) = (Default::default(), Default::default());
    let impact = HookImpact { buy_pct: pct, sell_pct: pct, buy, sell, buy_fail: None, sell_fail: None, refused: vec![] };
    let check = PoolCheck {
        venue: p.ctx.venue(),
        family: "uniswap_v3".into(),
        pool: r.clone(),
        asset: Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) },
        group: HookGroup::B,
        impact: CheckState::Known(impact),
        checked_at: Some(Utc::now()),
    };
    p.checks.update_pool(r, |f| f.hook = Some(check));
}

/// Ярусы кругов памяти через пул `r`, не проходящих через `not`.
async fn tiers(p: &Parts, r: &PoolRef, not: &PoolRef) -> Vec<u8> {
    let u = p.universe();
    let m = u.scan.lock().await;
    let through = |s: &[(PoolRef, Address)], x: &PoolRef| s.iter().any(|(p, _)| p == x);
    m.kept.values().filter(|k| through(&k.steps, r) && !through(&k.steps, not)).map(|k| k.tier).collect()
}

#[tokio::test]
async fn unmeasured_hook_waits_and_is_chosen() {
    let p = parts_from(DIR).await;
    tune(&p, &[]).await;
    for (n, v) in [("hooks.allowed_groups", json!("A+B")), ("hooks.max_impact_b_pct", json!(1))] {
        p.ctx.settings.set(n, Scope::Global, Some(v), "тест").await.unwrap();
    }
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let u = p.universe();
    let pick = async || universe_select::pick(&p.quoting_of(&u, false)).await.expect("отбор").0;
    let both = [CAKE_USDT_PCS, CAKE_USDT_UNI].map(PoolRef::Contract);
    let top = pick().await;
    let best = both.iter().find(|r| top.contains(r)).expect("пул CAKE–USDT в лучшем круге").clone();
    let hooked = both.iter().find(|r| **r != best).unwrap().clone();
    assert!(!top.contains(&hooked), "место одно");
    // Верх занят плохим кругом, крючок второго не мерян.
    let bad = Some(Err("квотер выше допуска".to_string()));
    p.checks.update_pool(&best, |f| (f.quoter.buy, f.quoter.sell) = (bad.clone(), bad.clone()));
    hook(&p, &hooked);
    assert!(pick().await.contains(&hooked), "крючок не измерился бы никогда");
    scan(&p).await;
    let waiting = tiers(&p, &hooked, &best).await;
    assert!(!waiting.is_empty() && waiting.iter().all(|t| *t == cycle_grade::WAIT), "{waiting:?}");
    assert!(u.scan.lock().await.subjects().0.contains(&hooked), "ждущий круг — на проверку");
    // Рынок меряет крючки всех пулов: там отказ, как раньше.
    let (e, facts) = (p.registry.entry(&hooked).unwrap(), p.checks.pool_arc(&hooked));
    assert!(cycle_grade::grade(&p.ctx, &e, &facts, Side::Buy).unwrap_err().contains("ещё не измерено"));
    measured(&p, &hooked);
    scan(&p).await;
    assert!(tiers(&p, &hooked, &best).await.iter().all(|t| *t == cycle_grade::GOOD), "крючок измерен");
}

/// Пулы записи — свои у вселенной; сверки нет ни у одного.
fn own_pools() -> Vec<Entry> {
    let got = load(DIR);
    vec![
        v3(&got, "CAKE-USDT pcs_v3", true, 50, 2500, (-3, 3), CAKE_USDT_PCS, CAKE, USDT),
        v3(&got, "CAKE-USDT uni_v3", false, 60, 3000, (-3, 3), CAKE_USDT_UNI, CAKE, USDT),
        v3(&got, "CAKE-WBNB pcs_v3", true, 50, 2500, (-8, -2), CAKE_WBNB_PCS, CAKE, WBNB),
        v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT),
        v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE),
        v3(&got, "BTCB-WBNB pcs_v3", true, 10, 500, (15, 21), BTCB_WBNB_PCS, BTCB, WBNB),
    ]
}

#[tokio::test]
async fn waiting_circle_is_checked_before_the_next_pick() {
    let p = Parts::new(ctx().await);
    tune(&p, &[("dex.quoter_check_s", json!(900)), ("dex.verify_retry_s", json!(1))]).await;
    let u = p.universe();
    u.tokens.sync(Some(&p.tokens), &tokens_universe::anchor(&p.ctx));
    [CAKE, USDT, WBNB, BTCB].iter().for_each(|t| u.tokens.remember_decimals(*t, 18));
    let (out, _events) = mpsc::channel(4096);
    let (pools, wake) = (universe_pools::build(&p, &u, out, None), Arc::new(Notify::new()));
    u.unrated.filled(); // стартовой фазы нет: следующий отбор — через 900 с
    tokio::spawn(universe_select::run(p.clone(), u.clone(), pools.clone(), wake.clone(), true));
    own_pools().into_iter().for_each(|e| u.reg.put(e));
    wake.notify_one();
    let until = async |ok: &dyn Fn() -> bool| {
        for _ in 0..500 {
            if ok() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    };
    assert!(until(&|| !pools.check_refs().is_empty()).await, "первого отбора нет");
    tokio::time::sleep(Duration::from_millis(2500)).await; // последний отбор стартовой фазы прошёл
    let all: Vec<PoolRef> = own_pools().iter().map(|e| e.pool.reference.clone()).collect();
    scan(&p).await;
    let (found, _) = u.scan.lock().await.subjects();
    let late: Vec<&PoolRef> = all.iter().filter(|r| found.contains(r) && !pools.check_refs().contains(r)).collect();
    assert!(!late.is_empty(), "сцена: проход нашёл круги только через отобранные пулы: {found:?}");
    universe_select_wait::tell(&u).await;
    let pass = u.scan.lock().await; // следующий проход держит память кругов: служба её не ждёт (640-1)
    assert!(until(&|| late.iter().all(|r| pools.check_refs().contains(r))).await, "круг ждёт периода отбора");
    let (ps, ts) = pass.subjects();
    assert!(u.selected.holds(&ps, &ts), "тот же набор будил бы отбор снова");
}

#[tokio::test]
async fn proceeds_pools_are_always_chosen() {
    let p = parts_from(DIR).await;
    tune(&p, &[]).await;
    graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
    let u = p.universe();
    let both = [CAKE_USDT_PCS, CAKE_USDT_UNI].map(PoolRef::Contract);
    let pick = async || universe_select::pick(&p.quoting_of(&u, false)).await.expect("отбор").0;
    let one = pick().await;
    assert!(!both.iter().all(|r| one.contains(r)), "место одно");
    p.ctx.settings.set("dex_dex.proceeds_token", Scope::Venue("bsc_dex".into()), Some(json!(format!("CAKE {CAKE:#x}"))), "тест").await.unwrap();
    let got = pick().await;
    assert!(both.iter().all(|r| got.contains(r)), "обмену выручки нечем меняться: {got:?}");
}
