//! Файл: tests/two_swaps_594.rs
//! Что делает: решение 594 (T-C9) — чему равна разность S(p + x) − S(p) против второго из двух НАСТОЯЩИХ обменов подряд:
//! записи eth_simulateV1 BSC и Arbitrum (tests/data/two_swaps_2026-12-23), по пулу каждого вида; взвешенный Balancer — ещё
//! с p′ = p / (1 − f). И то же правило в коде бота (quote/after_book.rs) — на записанном состоянии взвешенного пула ACSI.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, tests/cross_common (окружение), arb::venues::bsc_dex::quote::after_book.

mod cross_common;
mod route_common;

use std::sync::Arc;

use alloy_primitives::{Address, B256, U256};
use arb::core::types::{PoolKind, PoolRef, PoolState, VaultCurve};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{families, load_balancer};
use arb::venues::bsc_dex::quote::after_book::{Book, Step};
use arb::venues::bsc_dex::quote::pool_quote;
use serde_json::Value;

fn json(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn num(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

/// Относительное отклонение b от a, в долях 1e-9 (знак: + — больше).
fn off(a: U256, b: U256) -> i64 {
    let part = |x: U256| i64::try_from(x * U256::from(1_000_000_000u64) / a).unwrap();
    if b >= a { part(b - a) } else { -part(a - b) }
}

#[test]
fn difference_against_two_real_swaps_by_kind() {
    let mut seen = Vec::new();
    for chain in ["bsc", "arbitrum"] {
        let r = json(&format!("tests/data/two_swaps_2026-12-23/{chain}.json"));
        for p in r["pools"].as_array().unwrap() {
            let kind = p["kind"].as_str().unwrap().to_string();
            let (first, second) = (num(&p["first"]), num(&p["second"]));
            assert!(second < num(&p["alone"]), "{kind}: второй обмен хуже, чем без первого");
            let diff = num(&p["sum"]) - first;
            let gap = diff.abs_diff(second);
            match kind.as_str() {
                // Равенство до округления (у пройденных тиков — свои единицы): меньше 1e-9.
                "v3" | "v4" | "infinity_cl" | "solidly" | "solidly_stable" | "algebra" => {
                    assert!(off(second, diff).abs() <= 1, "{kind}: {gap}");
                }
                // Комиссия в резерве выхода и лесенка WooFi — разность не выше настоящего.
                "stableswap" | "ladder" => assert!(diff <= second, "{kind}"),
                // Комиссия остаётся в кривой: голая разность ВЫШЕ настоящего (V2 поэтому считается состоянием).
                "v2" => assert!(diff > second),
                "weighted" => {
                    assert!(diff > second);
                    let safe = num(&p["s_p2_x"]) - num(&p["s_p2"]);
                    assert!(safe <= second && off(second, safe) > -100_000, "{}", off(second, safe));
                }
                // LB — оценка: переменная комиссия растёт от первого обмена; завышение — миллиардные доли.
                "lb" => assert!(off(second, diff).abs() < 1_000, "{}", off(second, diff)),
                other => panic!("вид {other} не описан"),
            }
            seen.push(kind);
        }
    }
    for k in ["v2", "v3", "v4", "infinity_cl", "algebra", "solidly", "stableswap", "lb", "weighted", "ladder"] {
        assert!(seen.iter().any(|s| s == k), "нет записи вида {k}");
    }
}

/// Взвешенный пул Balancer V2 записи ACSI (блок 133699740): токены 0 и 1, комиссия и веса — из записи.
async fn weighted() -> (arb::venues::bsc_dex::parts::Parts, Entry) {
    let p = route_common::parts().await;
    let r = json("tests/data/balancer_acsi_2026-11-15/probe.json");
    let x = r["pools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["pool"] == "0x894ed9026de37afd9cce1e6c0be7d6b510e3ffe5")
        .unwrap();
    let list = |k: &str| x[k].as_array().unwrap().iter().map(num).collect::<Vec<U256>>();
    let tokens: Vec<Address> =
        x["tokens"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().parse().unwrap()).collect();
    let state = load_balancer::state(
        x["pool_id"].as_str().unwrap().parse::<B256>().unwrap(),
        &tokens,
        list("balances"),
        vec![U256::from(1u8); tokens.len()],
        num(&x["swapFee"]),
        false,
        VaultCurve::Weighted {
            weights: list("weights"),
        },
        (tokens[0], tokens[1]),
    )
    .unwrap();
    let mut e = cross_common::entry(&p, route_common::WBNB_USDT_V2);
    e.family = families::make("acsi", "balancer_v2").unwrap();
    e.pool.kind = PoolKind::VaultPool;
    e.pool.reference = PoolRef::Contract(x["pool"].as_str().unwrap().parse().unwrap());
    (e.pool.token0, e.pool.token1) = (tokens[0], tokens[1]);
    (e.coin, e.usdt) = (tokens[0], tokens[1]);
    e.pool.state = state;
    (p, e)
}

/// Наш второй обмен во взвешенном пуле не лучше настоящего: у пула после первого обмена вход прибавился целиком (комиссия
/// осталась в балансе), выход ушёл — это состояние хранилища Balancer V2 после swap.
#[tokio::test]
async fn weighted_pool_is_never_better_than_the_vault() {
    let (p, e) = weighted().await;
    let PoolState::VaultPool(s) = e.pool.state.clone() else {
        panic!("пул хранилища");
    };
    let step = Step {
        token_in: e.pool.token0,
        token_out: e.pool.token1,
        dec_in: 18,
        dec_out: 18,
        usable: None,
        entry: Arc::new(e.clone()),
    };
    let out = |e: &Entry, x: U256| pool_quote::swap(&p.ctx, e, e.pool.token0, true, x).unwrap().amount_out;
    for (a, b) in [(200u32, 500u32), (20, 50), (10, 10)] {
        let (first, mine) = (s.balances[0] / U256::from(a), s.balances[0] / U256::from(b));
        let mut after = s.clone();
        after.balances[0] += first;
        after.balances[1] -= out(&e, first);
        let mut moved = e.clone();
        moved.pool.state = PoolState::VaultPool(after);
        let truth = out(&moved, mine);
        let bare = out(&e, first + mine) - out(&e, first);
        let mut book = Book::default();
        book.foreign(&p.ctx, &step, first, &[step.pair()]);
        let got = book.ours(&p.ctx, &step, mine).unwrap();
        assert!(bare > truth, "голая разность завышает");
        assert!(got <= truth, "{got} > {truth}");
        assert!(off(truth, got) > -2_000_000, "не дальше 0,2 %: {}", off(truth, got));
    }
}
