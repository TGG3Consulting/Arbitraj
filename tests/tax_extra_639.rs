//! Файл: tests/tax_extra_639.rs
//! Что делает: решение 639 (639-3) — добавка ждущих кругов не трогает цикл налогов основного отбора (пулы
//! tests/data/routes_2026-10-29, настоящие отбор, проход и циклы налогов; узел держит ответ на время блока):
//! - основной цикл стоит на первой монете; добавка пришла раньше его конца — её пулы в наборе, её проверка идёт; узел ответил —
//!   проверены все монеты отбора, хотя следующий отбор — через 900 с (до 639-3 монета X оставалась «проверка не начиналась»);
//! - монета добавки ждёт недочитанный пул: пул дочитан и пришёл «пул готов» — проверка сразу, а не через tax.retry_s (3600 с;
//!   решение 641);
//! - добавки: идущая проверка не обрывается, монеты, пришедшие во время неё, идут следующими вместе.
//!
//! Условное: монета X — её пул с USDT взят по резервам записи WBNB–USDT; монеты второго теста — без пулов. Ключа кошелька проб
//! нет, поэтому итог проверки — «не задана настройка»: важно, что цикл до монеты дошёл.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, axum, arb::venues::bsc_dex::{check, parts, pools, quote}.

mod route_common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use axum::{Json, Router, routing::post};
use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::recheck::Queue;
use arb::venues::bsc_dex::check::tax_extra::Extra;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::node::heads::Heads;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{universe_pools, universe_select, universe_select_wait};
use arb::venues::bsc_dex::quote::cycle_scan_uni;
use arb::venues::bsc_dex::tokens_universe;
use route_common::*;

const GAS: u64 = 1_000_000_000;
const X: Address = Address::repeat_byte(0x66);

/// Площадка на узле, который отвечает на время блока только после открытия ворот. Ошибок нет.
async fn held(more: &[(&str, Value)]) -> (Parts, watch::Sender<bool>) {
    let (go, gate) = watch::channel(false);
    let reply = move |Json(b): Json<Value>| {
        let mut gate = gate.clone();
        async move {
            let r = match b["method"].as_str().unwrap_or_default() {
                "eth_chainId" => json!("0x38"),
                "eth_getBlockByNumber" => {
                    gate.wait_for(|open| *open).await.unwrap();
                    json!({"hash": format!("{:#066x}", 1), "timestamp": format!("{:#x}", Utc::now().timestamp())})
                }
                m => return Json(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32601, "message": m}})),
            };
            Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": r}))
        }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    let p = Parts::new(ctx().await);
    for name in ["http.timeout_ms", "http.body_idle_ms", "http.total_ms", "http.max_body_bytes"] {
        p.ctx.settings.set(name, Scope::Global, Some(json!(60_000)), "тест").await.unwrap();
    }
    for name in ["tax.recheck_interval_s", "tax.retry_s"] {
        p.ctx.settings.set(name, Scope::Global, Some(json!(3600)), "тест").await.unwrap();
    }
    let base = [
        ("bsc.node_http_url", json!(url)),
        ("bsc.node_http_rps", json!(1000)),
        ("dex_dex.universe_rps", json!(1000)),
        ("feed.stale_after_ms", json!(600_000)),
        ("feed.max_block_age_ms", json!(600_000)),
        ("check.probe_parallel", json!(1)),
    ];
    for (n, v) in base.iter().chain(more) {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v.clone()), "тест").await.unwrap();
    }
    (p, go)
}

/// Голова 100, время известно только у блока 99: первый, кому нужно время, ждёт узел, остальные берут время 99.
fn head(h: &Heads) {
    let secs = Utc::now().timestamp() as u64;
    h.remember_time(99, BlockTime { secs, millis: secs * 1000 });
    h.observe(100);
}

async fn until(ok: impl Fn() -> bool) -> bool {
    for _ in 0..500 {
        if ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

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

#[tokio::test]
async fn additions_during_a_check_go_next_together() {
    let (p, go) = held(&[]).await;
    p.tokens.set(&[arb::core::types::Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) }]);
    let (tx, _events) = mpsc::channel(64);
    let (pools, pass, mut extra) = (p.pools(tx), Queue::default(), Extra::default());
    head(&pools.heads);
    let coin = |i: u8| Address::repeat_byte(i);
    extra.add(&pools, &pass, [coin(1), USDT]);
    tokio::time::sleep(Duration::from_millis(300)).await; // проверка первой монеты стоит на узле
    extra.add(&pools, &pass, [coin(2)]);
    extra.add(&pools, &pass, [coin(3), coin(2)]);
    assert!(pass.take().0.is_empty(), "сцена: проверка уже кончилась");
    go.send(true).unwrap();
    let next = async || {
        loop {
            let got = pass.take().0;
            if !got.is_empty() {
                return got;
            }
            pass.notified().await;
        }
    };
    let wait = Duration::from_secs(10);
    let first = tokio::time::timeout(wait, next()).await.expect("идущую проверку оборвали");
    assert_eq!(first, HashSet::from([coin(1)]), "расчётная монета не проверяется");
    let second = tokio::time::timeout(wait, next()).await.expect("новые монеты потеряны");
    assert_eq!(second, HashSet::from([coin(2), coin(3)]));
}

#[tokio::test]
async fn an_addition_waiting_for_its_pool_wakes_by_the_ready_signal() {
    let (p, go) = held(&[]).await;
    go.send(true).unwrap();
    p.tokens.set(&[arb::core::types::Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) }]);
    let (tx, _events) = mpsc::channel(64);
    let (pools, pass, mut extra) = (p.pools(tx), Queue::default(), Extra::default());
    head(&pools.heads);
    let (coin, pool) = (Address::repeat_byte(1), PoolRef::Contract(Address::repeat_byte(2)));
    pools.loading.add(&[Found {
        family: base("pancakeswap_v2", Some(2500), Address::repeat_byte(2), coin, USDT).family,
        reference: pool.clone(),
        token0: coin,
        token1: USDT,
        coin,
        fee_pips: None,
        tick_spacing: None,
        bin_step: None,
        key: None,
        hooks: None,
    }]);
    extra.add(&pools, &pass, [coin]);
    let why = || pools.checks.coin(&coin).and_then(|c| c.wait).unwrap_or_default();
    assert!(until(|| why().contains("ещё загружаются")).await, "{}", why());
    tokio::time::sleep(Duration::from_millis(100)).await; // цикл встал ждать
    pools.signals.pool_ready();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(why().contains("ещё загружаются"), "пул ещё не дочитан: {}", why());
    pools.loading.done(&pool);
    pools.signals.pool_ready();
    assert!(until(|| !why().contains("ещё загружаются")).await, "монета ждёт tax.retry_s");
}
