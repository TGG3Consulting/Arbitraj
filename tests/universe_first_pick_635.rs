//! Файл: tests/universe_first_pick_635.rs
//! Что делает: решение 635 — первый отбор кругов вселенной для проверок (pools/universe_select.rs run,
//! universe_first_pick.rs) на записи пулов routes_2026-10-29 при dex.quoter_check_s = 900:
//! - старт с пустым графом: событие есть, пулов нет — отбора нет; граф наполнился — отбор сразу, а не через 15 минут;
//! - после непустого отбора — обычный период: новое событие отбора не даёт;
//! - пулы есть, круга нет: прирост меньше чем вдвое отбора не даёт, подключённый первый проход волн — даёт.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::pools::{universe_pools, universe_select}.

mod route_common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::{Notify, mpsc};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::parts_universe::Universe;
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{universe_pools, universe_select};
use route_common::*;

/// Площадка без бирж с пустой вселенной и идущей задачей отбора.
struct Stand {
    u: Universe,
    pools: Pools,
    wake: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Stand {
    async fn new() -> Stand {
        let p = Parts::new(ctx().await);
        for (n, v) in [
            ("dex.settlement_contract", json!(format!("{USDT:#x}"))),
            ("dex_dex.enabled", json!(true)),
            ("dex_dex.base_tokens", json!([format!("{USDT:#x}")])),
            ("dex_dex.max_cycle_len", json!(4)),
            ("dex_dex.max_cycles", json!(20)),
            ("dex.quoter_check_s", json!(900)),
        ] {
            p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
        }
        let u = p.universe();
        for t in [CAKE, USDT, BTCB, WBNB] {
            u.tokens.remember_decimals(t, 18);
        }
        let (out, _) = mpsc::channel(64);
        let pools = universe_pools::build(&p, &u, out, None);
        let wake = Arc::new(Notify::new());
        let task = tokio::spawn(universe_select::run(p, u.clone(), pools.clone(), wake.clone(), true));
        Stand { u, pools, wake, task }
    }

    /// Пул дочитан, событие — отбору (universe_kick.rs).
    fn put(&self, e: Entry) {
        self.add(e);
        self.wake.notify_one();
    }

    /// Пул — в реестр вселенной с пройденными проверками, без события.
    fn add(&self, e: Entry) {
        let r = e.pool.reference.clone();
        self.u.reg.put(e);
        self.u.checks.update_pool(&r, |f| {
            f.gas_buy = Some(120_000);
            f.gas_sell = Some(120_000);
            f.quoter.buy = Some(Ok(()));
            f.quoter.sell = Some(Ok(()));
            f.taxes = Some(clean_taxes());
        });
    }

    /// Отобран ли CAKE за `ms`.
    async fn picked(&self, ms: u64) -> bool {
        for _ in 0..ms / 20 {
            if self.pools.keeps_token(&CAKE) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }
}

/// Пулы записи: два CAKE–USDT (круг) и цепочка CAKE–BTCB–WBNB.
fn recorded() -> [Entry; 4] {
    let got = load("tests/data/routes_2026-10-29");
    [
        v3(&got, "CAKE-USDT pcs_v3", true, 50, 2500, (-3, 3), CAKE_USDT_PCS, CAKE, USDT),
        v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE),
        v3(&got, "BTCB-WBNB pcs_v3", true, 10, 500, (15, 21), BTCB_WBNB_PCS, BTCB, WBNB),
        v3(&got, "CAKE-USDT uni_v3", false, 60, 3000, (-3, 3), CAKE_USDT_UNI, CAKE, USDT),
    ]
}

#[tokio::test]
async fn empty_start_picks_as_soon_as_graph_fills() {
    let s = Stand::new().await;
    s.wake.notify_one();
    assert!(!s.picked(300).await, "пулов нет, а отбор есть");
    let [a, b, c, second] = recorded();
    for e in [a, second, b, c] {
        s.put(e);
    }
    assert!(s.picked(10_000).await, "граф наполнился — отбора нет");
    // Обычный период: набор сняли, событие пришло — нового отбора до конца периода нет.
    s.u.selected.set(HashSet::new(), HashSet::new());
    s.wake.notify_one();
    assert!(!s.picked(500).await, "отбор раньше dex.quoter_check_s");
    s.task.abort();
}

#[tokio::test]
async fn small_growth_waits_for_first_wave_pass() {
    let s = Stand::new().await;
    let [a, b, c, second] = recorded();
    for e in [a, b, c] {
        s.add(e);
    }
    s.wake.notify_one();
    assert!(!s.picked(1000).await, "круга нет, а отбор не пуст");
    // Было 3 пула, стало 4 — меньше чем вдвое: событие отбора не даёт.
    s.put(second);
    assert!(!s.picked(500).await, "отбор на каждый новый пул");
    s.u.unrated.filled();
    assert!(s.picked(10_000).await, "первый проход волн окончен — отбора нет");
    s.task.abort();
}
