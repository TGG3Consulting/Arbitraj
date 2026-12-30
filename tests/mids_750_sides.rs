//! Файл: tests/mids_750_sides.rs
//! Что проверяет: решение 750, суд С5 — у пары случая SPCXB берутся факты той стороны пула, куда входит токен шага, при обоих видах
//! записи (стороны в сцене разные):
//! - влияние и лесенка крючка в живой сборке пары (exec/live.rs): по пробе этой сделки — она пишется стороной пула;
//! - газ разрешений: замер пула (quote/approve_gas.rs units, approve_bundle.rs units).
//!
//! Условное: крючок группы B у пары, ключ кошелька — пример EIP-155, узел-заглушка без разрешений. Данные — запись случая
//! (tests/mids_750_common). Кто вызывает: cargo test.

mod mids_750_common;
mod route_common;

use std::sync::Arc;

use alloy_primitives::{Address, U256, address};
use axum::{Json, Router, routing::post};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use arb::core::types::{CheckState, HookGroup, HookImpact, HookInfo, HookStep, PoolCheck, Side, VenueId};
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::hook_trade::TradeHooks;
use arb::venues::bsc_dex::exec::live;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;
use arb::venues::bsc_dex::quote::{approve_bundle, approve_gas, graph_route};
use mids_750_common::deal::{cell, route};
use mids_750_common::{APPROVE_BUY, APPROVE_SELL, BACK, MARS, PAIR, SPCXB, UNI, USDT, asset, scene, set, zero};

const HOOK: Address = address!("0x00000000000000000000000000000000000000c0");

#[tokio::test]
async fn the_hook_impact_is_of_the_side_the_step_enters() {
    for spcxb_first in [true, false] {
        for (name, side) in [("покупка, одна доля", Side::Buy), ("продажа, одна доля", Side::Sell)] {
            let p = scene(spcxb_first).await;
            for (n, v) in [("hooks.allowed_groups", "A+B"), ("hooks.max_impact_b_pct", "5")] {
                p.ctx.settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
            }
            p.registry.update(&PAIR, |e| {
                e.pool.hooks = Some(HookInfo {
                    address: HOOK, group: HookGroup::B, dynamic_fee: false, before_swap: true, after_swap: false,
                    before_swap_returns_delta: false, after_swap_returns_delta: false, raw_bits: 0,
                });
            });
            // Лесенка: на стороне покупки пула 1 %, на стороне продажи 2 %.
            let at = |pct: Decimal| {
                let step = |power: u8| HookStep { amount_in: U256::from(10u8).pow(U256::from(power)), usd: Decimal::ONE, pct, coins: None, quoter_out: None };
                Arc::new(vec![step(0), step(30)])
            };
            let impact = HookImpact {
                buy_pct: Decimal::ONE, sell_pct: Decimal::TWO, buy: at(Decimal::ONE), sell: at(Decimal::TWO), buy_fail: None, sell_fail: None,
                refused: Vec::new(),
            };
            let check = PoolCheck {
                venue: VenueId("bsc_dex".into()), family: "pancakeswap_v2".into(), pool: PAIR, asset: asset("SPCXB", SPCXB), group: HookGroup::B,
                impact: CheckState::Known(impact), checked_at: None,
            };
            p.checks.update_pool(&PAIR, |f| f.hook = Some(check));
            let (q, taxes, r) = (p.quoting(), zero(), route(&p, &cell(name)));
            let v = Via { q: &q, coin: SPCXB, usdt: USDT, side, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
            let got = live::share(&v, &r.legs[0].hops, Decimal::ONE, false, &TradeHooks::default()).await;
            let path = got.unwrap_or_else(|e| panic!("{name}, SPCXB первым = {spcxb_first}: {}", e.message));
            let hop = path.hops.iter().find(|h| h.entry.pool.reference == PAIR).unwrap();
            let want = if hop.token_in == hop.entry.usdt { Decimal::ONE } else { Decimal::TWO };
            assert_eq!(hop.usable.hook_pct, want, "{name}, SPCXB первым = {spcxb_first}");
        }
    }
}

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
/// Пример EIP-155 (https://eips.ethereum.org/EIPS/eip-155, «Example») — тестовый ключ.
const KEY: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";

/// Узел-заглушка: разрешений у кошелька нет — на любой вопрос нули.
async fn node() -> String {
    let one = |v: &Value| json!({"jsonrpc": "2.0", "id": v["id"], "result": format!("0x{}", "0".repeat(192))});
    let reply = move |Json(b): Json<Value>| {
        let r = b.as_array().map_or_else(|| one(&b), |l| l.iter().map(one).collect());
        async move { Json::<Value>(r) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    url
}

#[tokio::test]
async fn the_approval_gas_is_of_the_side_the_wallet_pays_into() {
    let url = node().await;
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        for (n, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 9_000_000)] {
            p.ctx.settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
        }
        set(&p, "bsc.node_http_url", json!(url)).await;
        set(&p, "bsc.node_http_rps", json!(100_000)).await;
        let pw = || Zeroizing::new("pw".to_string());
        p.ctx.vault.create(pw(), KDF).await.unwrap();
        p.ctx.vault.change(pw(), "wallet.test.key", Some(Zeroizing::new(KEY.into())), KDF).await.unwrap();
        p.heads.observe(1000);
        let millis = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
        p.heads.remember_time(1000, BlockTime { secs: millis / 1000, millis });
        for n in ["feed.max_block_age_ms", "feed.stale_after_ms"] {
            set(&p, n, json!(600_000)).await;
        }
        for r in [UNI, BACK] {
            p.checks.update_pool(&r, |f| (f.quoter.buy, f.quoter.sell) = (Some(Err("закрыт тестом".into())), Some(Err("закрыт тестом".into()))));
        }
        for side in [Side::Sell, Side::Buy] {
            let (q, taxes) = (p.quoting(), zero());
            let v = Via { q: &q, coin: SPCXB, usdt: USDT, side, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
            let names = Names { usdt: (USDT, "USDT"), coin: (SPCXB, "SPCXB"), mids: &p.mids, gas: "BNB" };
            let quote = graph_route::quote(&v, &names, &asset("SPCXB", SPCXB), Decimal::ONE, U256::from(50_000_000u64)).await.unwrap();
            // Покупка платит USDT в пул (MARSCOIN, USDT); продажа — SPCXB в пару: её монета там бывает встречным токеном.
            let flipped = p.registry.get(&PAIR).unwrap().coin == MARS;
            let want = if side == Side::Buy || flipped { APPROVE_BUY } else { APPROVE_SELL };
            let one = approve_gas::units(&q, &quote, 18, 18).await.unwrap_or_else(|e| panic!("{side:?}: {}", e.message));
            assert_eq!(one, Some(want), "{side:?}, SPCXB первым = {spcxb_first}");
            let all = approve_bundle::units(&q, &quote, quote.route.as_ref().unwrap(), (18, 18)).await;
            assert_eq!(all.unwrap_or_else(|e| panic!("{side:?}: {}", e.message)), Some(want), "бандл: {side:?}, SPCXB первым = {spcxb_first}");
        }
    }
}
