//! Файл: tests/universe_first_pick_635.rs
//! Что делает: решение 635 — стартовая фаза отбора кругов вселенной (pools/universe_select.rs run, universe_first_pick.rs)
//! на записи пулов routes_2026-10-29 при dex.quoter_check_s = 900 и dex.verify_retry_s = 1:
//! - пулов нет — отбора нет; круг из двух пулов отобран, свои пулы удвоились — отобраны и новые, а не через 15 минут;
//! - прирост меньше чем вдвое ждёт конца фазы: последний отбор, дальше — обычный период;
//! - рынок с кругами: свои пулы вселенной отбираются по своему приросту;
//! - фоновый граф (dex.graph_background = да): снимка ещё нет или он пуст — повтор, а не обычный период; рынок пишет
//!   пулы без остановки — свои пулы вселенной всё равно отбираются (635-4).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::pools::{universe_pools, universe_select}.

mod route_common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::Address;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use arb::core::types::Asset;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::state::Checks;
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::pools::{graph, universe_pools, universe_select};
use arb::venues::bsc_dex::{parts::Parts, parts_universe::Universe, tokens_universe};
use route_common::*;

/// Площадка с пустой вселенной и идущей задачей отбора.
struct Stand {
    p: Parts,
    u: Universe,
    pools: Pools,
    wake: Arc<Notify>,
}

/// Пул дочитан и проверен. Ошибок нет.
fn put(reg: &Registry, checks: &Checks, e: Entry) {
    let r = e.pool.reference.clone();
    reg.put(e);
    checks.update_pool(&r, |f| {
        f.gas_buy = Some(120_000);
        f.gas_sell = Some(120_000);
        f.quoter.buy = Some(Ok(()));
        f.quoter.sell = Some(Ok(()));
        f.taxes = Some(clean_taxes());
    });
}

impl Stand {
    /// `market` — пулы рынка (своя голова — без него); `more` — ещё настройки площадки.
    async fn new(market: Vec<Entry>, more: &[(&str, Value)]) -> Stand {
        let p = Parts::new(ctx().await);
        let base = [
            ("dex.settlement_contract", json!(format!("{USDT:#x}"))),
            ("dex_dex.enabled", json!(true)),
            ("dex_dex.base_tokens", json!([format!("{USDT:#x}")])),
            ("dex_dex.max_cycle_len", json!(4)),
            ("dex_dex.max_cycles", json!(20)),
            ("dex.quoter_check_s", json!(900)),
            ("dex.verify_retry_s", json!(1)),
        ];
        for (n, v) in base.iter().chain(more) {
            p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v.clone()), "тест").await.unwrap();
        }
        let own = market.is_empty();
        for e in market {
            put(&p.registry, &p.checks, e);
        }
        let u = p.universe();
        for t in [CAKE, USDT, BTCB, WBNB] {
            p.tokens.remember_decimals(t, 18);
            u.tokens.remember_decimals(t, 18);
        }
        // Глубину рыночных пулов считает граф рынка; граф вселенной берёт готовую (registry_peer.rs depth_r).
        if !own {
            let coin = |t: Address, n: &str| Asset { chain: None, ticker: n.into(), contract: Some(t) };
            p.tokens.set(&[coin(USDT, "USDT"), coin(CAKE, "CAKE")]);
            graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф рынка");
        }
        // Как служба до сеанса (pools/universe.rs run): без якоря в списке фоновый граф вселенной не строится.
        u.tokens.sync(Some(&p.tokens), &tokens_universe::anchor(&p.ctx));
        let (out, _) = mpsc::channel(64);
        let pools = universe_pools::build(&p, &u, out, None);
        let wake = Arc::new(Notify::new());
        tokio::spawn(universe_select::run(p.clone(), u.clone(), pools.clone(), wake.clone(), own));
        Stand { p, u, pools, wake }
    }

    /// Свои пулы вселенной и одно событие отбору (universe_kick.rs).
    fn add(&self, list: Vec<Entry>) {
        for e in list {
            put(&self.u.reg, &self.u.checks, e);
        }
        self.wake.notify_one();
    }

    /// Отобран ли токен `t` за `ms`.
    async fn picked(&self, t: Address, ms: u64) -> bool {
        for _ in 0..ms / 20 {
            if self.pools.keeps_token(&t) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }
}

/// Круг записи: два пула CAKE–USDT.
fn circle() -> Vec<Entry> {
    let got = load("tests/data/routes_2026-10-29");
    vec![
        v3(&got, "CAKE-USDT pcs_v3", true, 50, 2500, (-3, 3), CAKE_USDT_PCS, CAKE, USDT),
        v3(&got, "CAKE-USDT uni_v3", false, 60, 3000, (-3, 3), CAKE_USDT_UNI, CAKE, USDT),
    ]
}

/// Ещё пулы записи: с ними круги идут и через WBNB, и через BTCB.
fn rest() -> [Entry; 4] {
    let got = load("tests/data/routes_2026-10-29");
    [
        v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE),
        v3(&got, "BTCB-WBNB pcs_v3", true, 10, 500, (15, 21), BTCB_WBNB_PCS, BTCB, WBNB),
        v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT),
        v3(&got, "CAKE-WBNB pcs_v3", true, 50, 2500, (-8, -2), CAKE_WBNB_PCS, CAKE, WBNB),
    ]
}

#[tokio::test]
async fn early_circle_does_not_hold_later_pools() {
    let s = Stand::new(vec![], &[]).await;
    s.add(vec![]);
    assert!(!s.picked(CAKE, 300).await, "пулов нет, а отбор есть");
    s.add(circle());
    assert!(s.picked(CAKE, 10_000).await, "граф наполнился — отбора нет");
    assert!(!s.pools.keeps_token(&WBNB));
    s.add(rest().into());
    assert!(s.picked(WBNB, 10_000).await, "своих пулов втрое больше — отбора нет");
}

#[tokio::test]
async fn small_growth_waits_for_end_of_start_phase() {
    let s = Stand::new(vec![], &[]).await;
    let [cake_btcb, btcb_wbnb, wbnb_usdt, _] = rest();
    let mut first = circle();
    first.extend([cake_btcb, btcb_wbnb]);
    s.add(first);
    assert!(s.picked(CAKE, 10_000).await);
    // Было 4 пула, стало 5: круг через WBNB есть, но прирост меньше чем вдвое.
    s.add(vec![wbnb_usdt]);
    assert!(!s.picked(WBNB, 2500).await, "отбор на каждый новый пул");
    s.u.unrated.filled();
    assert!(s.picked(WBNB, 10_000).await, "фаза кончилась — последнего отбора нет");
    // Обычный период: набор сняли — нового отбора нет.
    s.u.selected.set(HashSet::new(), HashSet::new());
    s.add(vec![]);
    assert!(!s.picked(CAKE, 2500).await, "отбор раньше dex.quoter_check_s");
}

#[tokio::test]
async fn own_pools_are_picked_beside_market_circles() {
    let s = Stand::new(circle(), &[]).await;
    s.add(vec![]);
    assert!(s.picked(CAKE, 10_000).await, "круг рынка не отобран");
    s.add(rest().into());
    assert!(s.picked(WBNB, 10_000).await, "свои пулы ждут обычного периода");
}

#[tokio::test]
async fn background_graph_without_snapshot_is_retried() {
    let s = Stand::new(vec![], &[("dex.graph_background", json!(true))]).await;
    s.add(circle());
    assert!(s.picked(CAKE, 20_000).await, "снимок появился — отбора нет");
    s.add(rest().into());
    assert!(s.picked(WBNB, 20_000).await, "своих пулов втрое больше — отбора нет");
}

/// 635-4: версия реестра вселенной растёт и от записей рынка, а её фоновый граф ими не будится.
#[tokio::test]
async fn busy_market_does_not_hold_background_graph() {
    let s = Stand::new(circle(), &[("dex.graph_background", json!(true))]).await;
    s.add(vec![]);
    assert!(s.picked(CAKE, 20_000).await, "круг рынка не отобран");
    // Рынок пишет пул не из круга: состояние круга (и его глубина) прежнее, версия реестра растёт.
    let [cake_btcb, own @ ..] = rest();
    let reg = s.p.registry.clone();
    let market = tokio::spawn(async move {
        loop {
            reg.put(cake_btcb.clone());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    s.add(own.into());
    assert!(s.picked(WBNB, 20_000).await, "отбор ждёт версии, которой у снимка не будет");
    market.abort();
}
