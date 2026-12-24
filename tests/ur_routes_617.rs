//! Файл: tests/ur_routes_617.rs
//! Что проверяет: решение 617 (T-584-ROUTES-BE) — обычный шаг через exec/chain_native.rs на записях маршрутов Base и Ethereum
//! (tests/data/routes_ur_{base,ethereum}_2026-12-24, scripts/record_ur_routes.py, Universal Router 2.1.2):
//! - команды chain_native::commands — ровно одна прежняя команда chain::routed_command, байт в байт;
//! - план сделки (exec/plan.rs build) — данные execute байт в байт исполненные в eth_simulateV1 на коде роутера сети: виды V2,
//!   V3, V4 двух ERC-20 — одним шагом в обе стороны, первым, средним и последним шагом пути из трёх пулов;
//! - каждый маршрут записи прошёл: получено = квотер, минимум + 1 — откат.
//!
//! BSC — tests/v4native_584_ur.rs. От чего зависит: exec/{chain, chain_native, plan, ur}.rs, v4native_rec, route_common.

mod route_common;
mod v4native_rec;

use std::collections::BTreeSet;

use alloy_primitives::{Address, Bytes, U256};
use serde_json::{Value, json as js};

use arb::core::types::{PoolKind, PoolRef};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::chain::{self, Step};
use arb::venues::bsc_dex::exec::plan::{self, Order};
use arb::venues::bsc_dex::exec::{chain_native, ur};
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::registry::Entry;
use v4native_rec::{adr, entry, json, num, txt};

/// Пул записи — записью реестра (DEX «x-617-<вид>»).
fn pool(base: &Entry, p: &Value) -> Entry {
    let fam = txt(&p["fam"]);
    if fam == "v4" {
        let mut e = entry(base, p);
        e.family = families::make("x-617-v4", "uniswap_v4").unwrap();
        return e;
    }
    let mut e = base.clone();
    (e.family, e.pool.kind) = match fam {
        "v2" => (families::make("x-617-v2", "uniswap_v2").unwrap(), PoolKind::V2),
        _ => (families::make("x-617-v3", "uniswap_v3").unwrap(), PoolKind::V3),
    };
    e.pool.reference = PoolRef::Contract(adr(&p["pool_id"]));
    (e.pool.token0, e.pool.token1) = (adr(&p["tokens"][0]), adr(&p["tokens"][1]));
    e.pool.fee_pips = p["fee"].as_u64().map(|x| x as u32);
    e
}

#[tokio::test]
async fn recorded_routes_are_the_bots() {
    for (net, router) in [
        ("base", "0xd6145b2d3f379919e8cdeda7b97e37c4b2ca9c40"),
        ("ethereum", "0x23617e59a5925b2a4bf75d73ff6711cd0b29de85"),
    ] {
        let dir = format!("tests/data/routes_ur_{net}_2026-12-24");
        assert!(std::fs::read_to_string(format!("{dir}/README.md")).unwrap().contains(router), "{net}");
        let p = route_common::parts().await;
        let permit2: Address = "0x000000000022d473030f116ddee9f6b43ac78ba3".parse().unwrap();
        for id in ["x-617-v2", "x-617-v3", "x-617-v4"] {
            for (k, x) in [("dex.universal_router", router), ("dex.permit2", "0x000000000022d473030f116ddee9f6b43ac78ba3"), ("dex.universal_router_version", "2.1.2")] {
                p.ctx.settings.set(k, Scope::Dex(id.into()), Some(js!(x)), "тест").await.unwrap();
            }
        }
        for (k, x) in [("dex.deadline_s", js!(300)), ("dex.approve_unlimited", js!(true)), ("dex.permit2_expiration_s", js!(3600))] {
            p.ctx.settings.set(k, Scope::Venue("bsc_dex".into()), Some(x), "тест").await.unwrap();
        }
        let base = p.quoting().reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
        let pools = json(&format!("{dir}/pools.json"));
        let target = (router.parse().unwrap(), permit2);
        let mut seen = BTreeSet::new();
        let rows = json(&format!("{dir}/routes.json"));
        for r in rows.as_array().unwrap() {
            let name = format!("{net} {}", txt(&r["route"]));
            assert_eq!((r["status"].as_u64(), r["min_plus_one_status"].as_u64()), (Some(1), Some(0)), "{name}");
            assert_eq!(r["got"], r["quoter_out"], "{name}");
            let sent: Bytes = txt(&r["input"]).parse().unwrap();
            // Кошелёк — владелец проверки баланса, последней команды.
            let wallet = {
                use alloy::sol_types::SolCall;
                let x = ur::IUniversalRouter::executeCall::abi_decode(&sent).unwrap();
                Address::from_slice(&x.inputs.last().unwrap()[12..32])
            };
            let list = r["steps"].as_array().unwrap();
            let mut steps = Vec::new();
            for (i, s) in list.iter().enumerate() {
                let (first, last) = (i == 0, i + 1 == list.len());
                let rec = pools.as_array().unwrap().iter().find(|x| x["pool_id"] == s["pool_id"]).unwrap();
                seen.insert((txt(&s["fam"]).to_string(), first, last));
                let order = Order {
                    token_in: adr(&s["token_in"]),
                    token_out: adr(&s["token_out"]),
                    amount_in: if first { num(&r["amount_in"]) } else { ur::CONTRACT_BALANCE },
                    min_out: num(&s["min_out"]),
                };
                steps.push(Step { entry: pool(&base, rec), order, from_wallet: first, to_wallet: last });
            }
            for s in &steps {
                let old = chain::routed_command(&p.ctx, s, ur::Format::Uniswap211, wallet, target).await.unwrap();
                let new = chain_native::commands(&p.ctx, s, ur::Format::Uniswap211, wallet, target).await.unwrap();
                assert_eq!(new, vec![old], "{name}: одна та же команда");
            }
            let now = r["deadline"].as_u64().unwrap() - 300;
            let built = plan::build(&p.ctx, &steps, wallet, now, true).await.unwrap();
            assert_eq!(built.router, target.0);
            assert_eq!(built.data(num(&r["base"])), sent, "{name}: данные бота = исполненные");
            assert_eq!(built.value(), U256::ZERO);
        }
        // Каждый вид: один шаг, первый, средний, последний.
        assert_eq!(seen.len(), 3 * 4, "{net}: {seen:?}");
    }
}
