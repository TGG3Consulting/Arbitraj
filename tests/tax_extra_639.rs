//! Файл: tests/tax_extra_639.rs
//! Что делает: решение 639 (639-3) — добавка ждущих кругов не трогает цикл налогов основного отбора (пулы
//! tests/data/routes_2026-10-29, настоящие отбор, проход и циклы налогов; узел держит ответ на время блока):
//! - основной цикл стоит на первой монете; добавка пришла раньше его конца — её пулы в наборе, её проверка идёт; узел ответил —
//!   проверены все монеты отбора, хотя следующий отбор — через 900 с (до 639-3 монета X оставалась «проверка не начиналась»);
//!
//! Очередь второго цикла — tests/tax_extra_queue_639.rs. Условное: монета X — её пул с USDT взят по резервам записи WBNB–USDT.
//! Ключа кошелька проб нет, поэтому итог проверки — «не задана настройка»: важно, что цикл до монеты дошёл.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, tax_extra_common}, arb::venues::bsc_dex::{pools, quote}.

mod route_common;
mod tax_extra_common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use serde_json::json;
use tokio::sync::{Notify, mpsc};

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{universe_pools, universe_select, universe_select_wait};
use arb::venues::bsc_dex::quote::cycle_scan_uni;
use arb::venues::bsc_dex::tokens_universe;
use route_common::*;
use tax_extra_common::{head, held, until};

const GAS: u64 = 1_000_000_000;
const X: Address = Address::repeat_byte(0x66);

fn own_pools() -> Vec<Entry> {
    let got = load("tests/data/routes_2026-10-29");
    vec![
        v3(&got, "CAKE-USDT pcs_v3", true, 50, 2500, (-3, 3), CAKE_USDT_PCS, CAKE, USDT),
        v3(&got, "CAKE-USDT uni_v3", false, 60, 3000, (-3, 3), CAKE_USDT_UNI, CAKE, USDT),
        v3(&got, "CAKE-WBNB pcs_v3", true, 50, 2500, (-8, -2), CAKE_WBNB_PCS, CAKE, WBNB),
        v2(&got, "WBNB-USDT v2", WBNB_USDT_V2, WBNB, USDT),
        v3(&got, "CAKE-BTCB uni_v3", false, 200, 10000, (-3, 3), CAKE_BTCB_UNI, BTCB, CAKE),
        v3(&got, "BTCB-WBNB pcs_v3", true, 10, 500, (15, 21), BTCB_WBNB_PCS, BTCB, WBNB),
        v2(&got, "WBNB-USDT v2", Address::repeat_byte(0x67), X, USDT),
    ]
}

#[tokio::test]
async fn an_addition_leaves_the_main_tax_pass_running() {
    let usdt = json!(format!("{USDT:#x}"));
    let (p, go) = held(&[
        ("dex_dex.enabled", json!(true)),
        ("dex.settlement_contract", usdt.clone()),
        ("dex_dex.base_tokens", json!([usdt])),
        ("dex_dex.max_cycle_len", json!(4)),
        ("dex_dex.max_cycles", json!(1)),
        ("dex_dex.probe_input_base", json!(100)),
        ("dex_dex.enum_max_branches", json!(100_000)),
        ("dex_dex.enum_max_ms", json!(60_000)),
        ("dex_dex.max_cycles_memory", json!(10)),
        ("dex_dex.proceeds_token", json!(format!("X {X:#x}"))),
        ("money.max_per_trade_usd", json!(100)),
        ("dex.native_wrapped", json!(format!("{WBNB:#x}"))),
        ("dex.quoter_check_s", json!(900)),
        ("dex.verify_retry_s", json!(1)),
    ])
    .await;
    let u = p.universe();
    u.tokens.sync(Some(&p.tokens), &tokens_universe::anchor(&p.ctx));
    [CAKE, USDT, WBNB, BTCB, X].iter().for_each(|t| u.tokens.remember_decimals(*t, 18));
    let (out, _events) = mpsc::channel(4096);
    let (pools, wake) = (universe_pools::build(&p, &u, out, None), Arc::new(Notify::new()));
    head(&pools.heads);
    u.unrated.filled(); // стартовой фазы нет: следующий отбор — через 900 с
    tokio::spawn(universe_select::run(p.clone(), u.clone(), pools.clone(), wake.clone(), true));
    own_pools().into_iter().for_each(|e| u.reg.put(e));
    wake.notify_one();
    // Цикл налогов до монеты дошёл: у неё есть итог или причина ожидания, а не «ещё не начиналась».
    let visited = |t: &Address| {
        pools.checks.coin(t).is_some_and(|c| c.wait.is_none_or(|w| !w.contains("ещё не начиналась")))
    };
    assert!(until(|| pools.checks.coin(&X).is_some()).await, "отбор взял X, основной цикл начат");
    tokio::time::sleep(Duration::from_millis(2500)).await; // последний отбор стартовой фазы прошёл
    let mut q = p.quoting_of(&u, false);
    q.plan_gas = Some(U256::from(GAS));
    cycle_scan_uni::scan(&q, U256::from(GAS), &u.scan, &u.changed).await.expect("проход вселенной");
    let (found, _) = u.scan.lock().await.subjects();
    let late: Vec<&PoolRef> = found.iter().filter(|r| !pools.check_refs().contains(r)).collect();
    assert!(!late.is_empty(), "сцена: проход нашёл круги только через отобранные пулы");
    let coins: HashSet<Address> = late.iter().map(|r| u.reg.entry(r).unwrap().coin).collect();
    universe_select_wait::tell(&u).await;
    assert!(until(|| late.iter().all(|r| pools.check_refs().contains(r))).await, "добавки нет");
    assert!(until(|| coins.iter().all(&visited)).await, "добавка ждёт основной цикл");
    assert!(!visited(&X), "сцена: основной цикл уже кончился");
    go.send(true).unwrap();
    assert!(until(|| [X, CAKE].iter().all(&visited)).await, "добавка оборвала основной цикл");
}
