//! Файл: tests/mids_750_exit.rs
//! Что проверяет: решение 750, вторая критика (Б1) — продажа купленного через пул с налогом, где монеты сделки нет, на НАСТОЯЩЕЙ
//! котировке (Quoting::priced): маршрут считается в другом потоке (quote/cpu.rs), куда признак «продажа выхода»
//! (gateway/exit_scope.rs) не переносится. Раньше quote/mid_gate.rs спрашивал его там и закрывал выход.
//! - налога нет — маршрут есть и без признака: сцена исправна, дальше решает только налог;
//! - налог 3 % — продажа пути «биржа → DEX» отвергнута, продажа купленного идёт через этот пул.
//!
//! Узел — заглушка: цена газа, разрешения и балансы велики. Условное: монета X (tests/mids_750_common/other.rs).
//! Кто вызывает: cargo test. От чего зависит: tests/{mids_750_common, route_common}.

mod mids_750_common;
mod route_common;

use alloy_primitives::U256;
use axum::{Json, Router, routing::post};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use arb::core::types::{CheckState, Side};
use arb::gateway::exit_scope;
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use mids_750_common::other::{X, close, place, pools};
use mids_750_common::{BACK, PAIR, asset, check, facts, pool_taxes, set, zero};

const KDF: KdfParams = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
/// Пример EIP-155 (https://eips.ethereum.org/EIPS/eip-155, «Example») — тестовый ключ, как tests/ladder_path/scene.rs.
const KEY: &str = "0x4646464646464646464646464646464646464646464646464646464646464646";

/// Узел: цена газа 0,1 Gwei, разрешения ERC-20 и Permit2 (0x927da105: сумма, срок, номер) есть, прочее — большое число.
async fn node() -> String {
    let one = |v: &Value| {
        let big = format!("{:#066x}", U256::from(10).pow(U256::from(30)));
        let tx = &v["params"][0];
        let input = tx.get("input").or(tx.get("data")).and_then(Value::as_str).unwrap_or("");
        let r = match v["method"].as_str() {
            Some("eth_gasPrice") => "0x5f5e100".to_string(),
            _ if input.starts_with("0x927da105") => format!("{big}{:064x}{:064x}", (1u64 << 48) - 1, 0),
            _ => big,
        };
        json!({"jsonrpc": "2.0", "id": v["id"], "result": r})
    };
    let reply = move |Json(b): Json<Value>| {
        let r = b.as_array().map_or_else(|| one(&b), |l| l.iter().map(one).collect());
        async move { Json::<Value>(r) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    url
}

/// Всё, что нужно полной котировке сверх сцены: кошелёк, узел, канал, цена газа, свежая голова.
async fn ready(p: &Parts) {
    let pw = || Zeroizing::new("pw".to_string());
    p.ctx.vault.create(pw(), KDF).await.unwrap();
    p.ctx.vault.change(pw(), "wallet.test.key", Some(Zeroizing::new(KEY.into())), KDF).await.unwrap();
    route_common::channel(p, "club48", "bundle").await;
    for (n, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 9_000_000)] {
        p.ctx.settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
    for (n, v) in [
        ("bsc.node_http_url", json!(node().await)), ("bsc.node_http_rps", json!(100_000)), ("dex.router_mode", json!("graph")),
        ("dex.swap_mode", json!("direct")), ("dex.gas_mode", json!("legacy")), ("send.gas_price_markup_pct", json!("0")),
        ("feed.stale_after_ms", json!(600_000)), ("feed.max_block_age_ms", json!(600_000)),
    ] {
        set(p, n, v).await;
    }
    check(p, "X", X, CheckState::Known(zero()));
    let now = u64::try_from(Utc::now().timestamp_millis()).unwrap();
    p.heads.observe(100);
    p.heads.remember_time(100, BlockTime { secs: now / 1000, millis: now });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_coin_is_sold_through_a_taxed_pool_of_other_coins() {
    for first in [true, false] {
        let p = place(first).await;
        ready(&p).await;
        // Прямой пул SPCXB — USDT закрыт: остался один путь — через налоговую пару.
        close(&p, &BACK);
        let (coin, qty) = (asset("X", X), Decimal::from(500));
        facts(&p, &PAIR, pool_taxes(Decimal::ZERO, Decimal::ZERO));
        let clean = p.quoting().priced(&coin, Side::Sell, qty).await.unwrap_or_else(|e| panic!("без налога: {}", e.message));
        assert!(pools(&clean).contains(&PAIR), "SPCXB первым = {first}");

        facts(&p, &PAIR, pool_taxes(Decimal::from(3), Decimal::from(3)));
        let path = p.quoting().priced(&coin, Side::Sell, qty).await.map(|q| pools(&q));
        assert!(path.is_err(), "продажа пути взяла налог, которого нет в цене: {path:?}");
        let held = exit_scope::scope(None, async { p.quoting().priced(&coin, Side::Sell, qty).await }).await;
        let held = held.unwrap_or_else(|e| panic!("продажа купленного закрыта, SPCXB первым = {first}: {}", e.message));
        assert!(pools(&held).contains(&PAIR), "SPCXB первым = {first}");
    }
}
