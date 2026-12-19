//! TASKS №133 (Н12 (1)), по критике хвостов — сам pools/invalidated.rs send: канал ядра полон (ёмкость 1), пулы
//! ждут в общем наборе (dex.pool_events_keep = да) — Invalidated уходит после пулов, ждавших раньше, и до пула, отданного
//! позже. Пулы — пары Motoswap Ethereum из снимка tests/data/first_run_dex_2026-11-26/motoswap_ethereum.json.gz
//! (в реестре — доставщик берёт только живые пулы реестра).
use super::send;
use crate::core::types::{Pool, PoolRef, PoolState, VenueId};
use crate::gateway::events::MarketEvent;
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::{hashflow::recovery_tests, pools::{emit_pool, families, registry::Entry}};
use alloy_primitives::{Address, U256};
use flate2::read::GzDecoder;
use serde_json::{Value, json};

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Пара снимка n — запись реестра (V2-резервы пары).
fn pair(f: &'static families::Family, a: &Value, n: usize) -> Entry {
    let r = &a["directory"]["pairs"][n];
    let amount = |i: usize| r["reserves"][i].as_str().unwrap().parse::<U256>().unwrap();
    let block = a["block"].as_u64().unwrap();
    Entry {
        family: f,
        pool: Pool {
            venue: VenueId("eth_dex".into()),
            family: f.id.into(),
            kind: f.kind,
            reference: PoolRef::Contract(addr(&r["pool"])),
            token0: addr(&r["tokens"][0]),
            token1: addr(&r["tokens"][1]),
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            hooks: None,
            state: PoolState::V2 { reserve0: amount(0), reserve1: amount(1) },
            block,
            received_at: chrono::Utc::now(),
        },
        ticker: String::new(),
        coin: addr(&r["tokens"][0]),
        usdt: addr(&r["tokens"][1]),
        key: None,
        ticks: None,
        bins: None,
        synced_block: block,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    }
}

fn tag(ev: &MarketEvent, pools: &[Pool]) -> String {
    match ev {
        MarketEvent::Pool(p) => format!("P{}", pools.iter().position(|x| x.reference == p.reference).unwrap()),
        MarketEvent::Invalidated { ticker, .. } => format!("inv {ticker}"),
        _ => "?".into(),
    }
}

#[tokio::test]
async fn send_keeps_order_with_pools_of_the_full_channel() {
    let a: Value = serde_json::from_reader(GzDecoder::new(
        &include_bytes!("../../../../tests/data/first_run_dex_2026-11-26/motoswap_ethereum.json.gz")[..],
    ))
    .unwrap();
    let f = families::make("motoswap-ethereum", "motoswap_v2").unwrap();
    let dir = recovery_tests::directory("invalidated-order", 1);
    let parts = recovery_tests::parts(&dir, 1, Address::ZERO).await;
    parts.ctx.settings.set("dex.pool_events_keep", Scope::Venue(parts.ctx.venue().0), Some(json!(true)), "test").await.unwrap();
    let entries: Vec<Entry> = (0..3).map(|n| pair(f, &a, n)).collect();
    for e in &entries {
        parts.registry.put(e.clone());
    }
    let pools: Vec<Pool> = entries.iter().map(|e| e.pool.clone()).collect();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<MarketEvent>(1);
    let p = parts.pools(tx);
    assert!(emit_pool::emit(&p, pools[0].clone()).is_ok());
    assert!(emit_pool::emit(&p, pools[1].clone()).is_ok());
    send(&p, entries[1].coin, "COIN1".into());
    assert!(emit_pool::emit(&p, pools[2].clone()).is_ok());
    let mut got = vec![];
    for _ in 0..4 {
        got.push(tag(&rx.recv().await.unwrap(), &pools));
    }
    assert_eq!(got, ["P0", "P1", "inv COIN1", "P2"]);
}
