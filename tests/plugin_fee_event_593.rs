//! Файл: tests/plugin_fee_event_593.rs
//! Что делает: решение 593 (И1) — событие Fee(uint16) пула с комиссией от beforeSwap (вид
//! algebra_integral_base_plugin_v1_2, Thirdfy) не идёт путём «только комиссия» (dex.event_refresh_fee_only = да читает
//! fee(), а она не комиссия обмена) — полное чтение с пробой. Прежний вид (Henjin) — как раньше. Записанные события —
//! tests/data/algebra_plugin_fee_2026-12-23/base_fee_events.json, состояния — base_simulated.json той же папки.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common. Моков нет.

mod route_common;

use std::time::Duration;

use serde_json::{Value, json};

use arb::core::types::{PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::events::{self, Applied};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{event_flags, families, integral_fee};

const DIR: &str = "tests/data/algebra_plugin_fee_2026-12-23";

fn json(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(format!("{DIR}/{name}")).unwrap()).unwrap()
}

/// Пул записи под видом `kind`: цена, тик, ликвидность и комиссия — из первого блока записи.
fn entry(base: &Entry, dex: &str, kind: &str, address: &Value) -> Entry {
    let book = json("base_simulated.json");
    let row = book["blocks"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["pool"] == *address)
        .unwrap()
        .clone();
    let num = |v: &Value| v.as_str().unwrap().to_string();
    let mut e = base.clone();
    e.family = families::make(dex, kind).unwrap();
    e.pool.reference = PoolRef::Contract(address.as_str().unwrap().parse().unwrap());
    e.pool.state = PoolState::Algebra {
        sqrt_price_x96: num(&row["globalState()"][0]).parse().unwrap(),
        tick: num(&row["globalState()"][1]).parse().unwrap(),
        liquidity: num(&row["liquidity()"][0]).parse().unwrap(),
        fee: num(&row["fee()"][0]).parse().unwrap(),
        fee_otz: None,
    };
    e
}

#[tokio::test]
async fn fee_event_of_the_probed_kind_is_a_full_read() {
    let p = route_common::parts().await;
    let base = p
        .registry
        .get(&PoolRef::Contract(route_common::CAKE_USDT_UNI))
        .unwrap();
    let book = json("base_fee_events.json");
    let mut seen = Vec::new();
    for row in book["events"].as_array().unwrap() {
        let dex = row["dex"].as_str().unwrap();
        let (kind, only_fee) = match dex {
            "thirdfy" => ("algebra_integral_base_plugin_v1_2", false),
            _ => ("algebra_integral_base_plugin_v1", true),
        };
        let mut e = entry(&base, dex, kind, &row["log"]["address"]);
        let log = serde_json::from_value(row["log"].clone()).unwrap();
        assert!(matches!(events::apply(&mut e, &log), Applied::Fee(_)));
        assert!(
            !integral_fee::fits(&p.ctx, &e, false, false),
            "настройка не задана — как раньше"
        );
        let set = p.ctx.settings.set(
            event_flags::FEE_ONLY,
            Scope::Dex(dex.into()),
            Some(json!(true)),
            "тест",
        );
        set.await.unwrap();
        for _ in 0..300 {
            if event_flags::fee_only(&p.ctx, e.family) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(event_flags::fee_only(&p.ctx, e.family));
        assert_eq!(
            integral_fee::fits(&p.ctx, &e, false, false),
            only_fee,
            "{dex}"
        );
        seen.push(dex);
    }
    assert!(
        seen.contains(&"thirdfy") && seen.contains(&"henjin"),
        "{seen:?}"
    );
}
