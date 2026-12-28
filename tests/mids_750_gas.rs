//! Файл: tests/mids_750_gas.rs
//! Что проверяет: решение 750 — у маршрута через промежуточную при любом порядке списка промежуточных:
//! - газ разрешений бандла (quote/approve_bundle.rs plan) спрашивается у монеты, которую платит кошелёк, а не у монеты записи
//!   первого пула;
//! - источник встречного токена для пробы налогов (check/taxes_util.rs quote_source) — любой пул, где токен лежит, с какой бы
//!   стороны записи он ни был: иначе после смены порядка пула-источника нет, и пул не торгуется без срока.
//!
//! Узел — заглушка: баланс больше любой пробы. Данные — запись случая SPCXB (tests/mids_750_common). Кто вызывает: cargo test.

mod mids_750_common;
mod route_common;

use alloy_primitives::U256;
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

use arb::core::types::{PoolRef, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::taxes_util::{Sources, quote_source};
use arb::venues::bsc_dex::quote::approve_bundle;
use mids_750_common::{MARS, PAIR, SPCXB, USDT, cell, route, scene, set};

#[tokio::test]
async fn approvals_are_asked_for_the_coin_the_wallet_pays() {
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        for (name, side, pays) in [
            ("покупка, две доли", Side::Buy, USDT),
            ("продажа, две доли", Side::Sell, SPCXB),
            ("продажа, одна доля", Side::Sell, SPCXB),
            ("продажа MARSCOIN через SPCXB", Side::Sell, MARS),
        ] {
            let units = approve_bundle::plan(&p.quoting(), &route(&p, &cell(name)), side).unwrap();
            assert!(!units.is_empty());
            for u in units {
                assert_eq!(u.token, pays, "{name}, SPCXB первым = {spcxb_first}");
            }
        }
    }
}

/// Узел-заглушка: на любой вопрос — большой баланс.
async fn node() -> String {
    let one = |v: &Value| json!({"jsonrpc": "2.0", "id": v["id"], "result": format!("{:#066x}", U256::from(10).pow(U256::from(30)))});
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
async fn the_probe_source_is_any_pool_that_holds_the_token() {
    let url = node().await;
    for spcxb_first in [true, false] {
        let p = scene(spcxb_first).await;
        for (n, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 9_000_000)] {
            p.ctx.settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
        }
        set(&p, "bsc.node_http_url", json!(url)).await;
        set(&p, "bsc.node_http_rps", json!(100_000)).await;
        let PoolRef::Contract(pair) = PAIR else { panic!("адрес") };
        for token in [MARS, SPCXB, USDT] {
            // Проверяется сама пара: источник — другой пул с этим токеном.
            let got = quote_source(&p.ctx, &p.registry, &Sources::default(), token, Some(pair), U256::from(1u8), |_| true).await;
            let from = got.unwrap_or_else(|e| panic!("{}", e.message));
            assert!(from.is_some_and(|a| a != pair), "SPCXB первым = {spcxb_first}: нет источника {token}");
        }
    }
}
