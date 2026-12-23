//! Файл: venues/bsc_dex/pools/load_woo_tests.rs
//! Что делает: решение 596 (И7) — чтение пары WooFi перед сделкой по записи BSC (tests/data/woofi_chains_2026-12-23/
//! bsc_reads.json, два узла): два последовательных шага и три обращения к узлу (было четыре и четыре); лесенка — ответы
//! записи. Реализация сменилась — лесенки нет и второго шага нет.
//! Кто вызывает: cargo test. От чего зависит: replay_node.rs. Настройки: нет.

use alloy_primitives::Address;
use serde_json::{Value, json};

use super::super::super::replay_node::{self, Node};
use super::super::families;
use super::load;
use crate::core::types::{Asset, LadderPoint, OraclePmmData, PoolState};
use crate::settings::scope::Scope;

const ID: &str = "woofi-bsc";

fn book() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/data/woofi_chains_2026-12-23/bsc_reads.json"
    ))
    .unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

async fn node(tag: &str, implementation: &str) -> Node {
    let b = book();
    let n = replay_node::start(
        tag,
        (56, "bsc_dex", "bsc"),
        b["rpc"].as_array().unwrap().clone(),
        &[],
    )
    .await;
    n.set(
        "venue.quote_asset",
        Scope::Venue("bsc_dex".into()),
        json!("USDT"),
    )
    .await;
    for (k, v) in [
        ("dex.oracle", b["oracle"].clone()),
        ("dex.pool_implementation", json!(implementation)),
        ("dex.pmm_ladder_usd", b["ladder_usd"].clone()),
    ] {
        n.set(k, Scope::Dex(ID.into()), v).await;
    }
    let asset = |ticker: &str, a: &Value| Asset {
        chain: None,
        ticker: ticker.into(),
        contract: Some(addr(a)),
    };
    n.parts
        .tokens
        .set(&[asset("USDT", &b["quote"]), asset("BNB", &b["base"])]);
    for a in [&b["quote"], &b["base"]] {
        n.parts.tokens.remember_decimals(addr(a), 18);
    }
    n
}

async fn read(n: &Node) -> OraclePmmData {
    let (b, p) = (book(), &n.parts);
    let (coin, quote) = (addr(&b["base"]), addr(&b["quote"]));
    let f = families::make(ID, "woofi_v2").unwrap();
    n.take();
    let s = load(
        &p.ctx,
        &p.tokens,
        &p.registry,
        f,
        addr(&b["pool"]),
        coin,
        (quote, coin),
        b["tag"].as_str().unwrap(),
    );
    match s.await.unwrap() {
        PoolState::OraclePmm(d) => *d,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn pair_is_read_in_two_steps() {
    let b = book();
    let n = node("woo-steps", "0x7b5fdb8c89a616d319202704b0ea18b168654281").await;
    let d = read(&n).await;
    // Шаг 1: state, paused, wooracle, 3 суммы первой стороны (пачка) и рядом слот реализации; шаг 2: 3 суммы второй.
    assert_eq!(n.take(), (10, 3, 2), "запросы, обращения, шаги");
    let outs = |l: &[LadderPoint]| {
        l.iter()
            .map(|p| p.amount_out.to_string())
            .collect::<Vec<_>>()
    };
    let want = |k: &str| {
        b[k].as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (outs(&d.ladder_quote_in), outs(&d.ladder_base_in)),
        (want("quote_in"), want("base_in"))
    );
    assert!(d.feasible && !d.paused);
}

#[tokio::test]
async fn changed_implementation_has_no_ladder_and_no_second_step() {
    let n = node("woo-changed", "0x00000000000000000000000000000000000000aa").await;
    let d = read(&n).await;
    assert_eq!(n.take(), (7, 2, 1), "запросы, обращения, шаги");
    assert!(d.ladder_quote_in.is_empty() && d.ladder_base_in.is_empty());
}
