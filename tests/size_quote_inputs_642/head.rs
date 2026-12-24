//! Файл: tests/size_quote_inputs_642/head.rs
//! Что делает: решение 642 — каноничность головы пулов Ambient и Fluid DEX Lite как вход отпечатка (часть
//! tests/size_quote_inputs_642.rs).
//! Кто вызывает: tests/size_quote_inputs_642.rs.
//! От чего зависит: tests/qpause_581_order/{node, stand}.rs.

use std::sync::Arc;

use alloy_primitives::B256;
use serde_json::Value;

use arb::core::types::PoolState;
use arb::core::types::ambient::Clock;

use crate::{Steps, node, stand};

/// Номер и хеш записанного заголовка.
fn header(rec: &Value, n: &str) -> (u64, B256) {
    let hash = rec["blocks"][n]["header"]["hash"].as_str().unwrap();
    (n.parse().unwrap(), hash.parse().unwrap())
}

#[tokio::test]
async fn head_of_ambient_and_fluid_lite_changes_the_stamp() {
    let mut seen = [0; 2];
    for (file, next) in [
        ("order_ambient_26584860_26584864.json.gz", "26584873"),
        ("order_fluid_25928915_25928919.json.gz", "25928915"),
    ] {
        let rec = Arc::new(node::record(file));
        for case in rec["cases"].as_array().unwrap() {
            let stand = stand::stand(&rec, case, 200).await;
            let p = &stand.p;
            let mut e = stand.full().await;
            // Своя голова теста: реестр по смене своей закрыл бы пул сам и сменил бы его поколение.
            let clock = Clock::default();
            let (at, other) = (header(&rec, &stand.h.to_string()), header(&rec, next));
            clock.advance(Some(at));
            match &mut e.pool.state {
                PoolState::Ambient(st) => {
                    (st.stamp, seen[0]) = (clock.stamp(at.0, at.1), seen[0] + 1)
                }
                PoolState::FluidDexLite(st) => {
                    (st.stamp, seen[1]) = (clock.stamp(at.0, at.1), seen[1] + 1)
                }
                _ => panic!("{file}: другой вид пула"),
            }
            e.valid = true;
            p.registry.put(e.clone());
            let mut s = Steps::new(p, e.coin);
            clock.advance(Some(other));
            s.moved("голова другая");
            clock.advance(Some(at));
            s.moved("голова снова та же");
            clock.advance(Some((at.0, other.1)));
            s.moved("другой хеш на том же номере");
            clock.advance(Some(at));
            s.moved("прежний хеш");
            clock.advance(None);
            s.moved("голова потеряна");
        }
    }
    assert_eq!(seen, [1, 2], "Ambient и Fluid DEX Lite");
}
