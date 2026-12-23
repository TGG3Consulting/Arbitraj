//! Файл: venues/bsc_dex/pools/plugin_swap_fee_tests.rs
//! Что делает: решение 593 — чтение пула Thirdfy целиком (base_plugin_v1::check) по записи узла: локальный узел отдаёт
//! записанный ответ на точно такой же запрос, на прочие — ошибку. Проверяется комиссия обоих видов, число запросов и
//! отказ с причиной, когда узел не знает eth_simulateV1.
//! Кто вызывает: cargo test. От чего зависит: tests/data/algebra_plugin_fee_2026-12-23/base_thirdfy_reads.json
//! (scripts/record_plugin_swap_fee.py), config/first_run_dex.json. Настройки: нет.

use alloy_primitives::{Address, U512};
use serde_json::{Value, json, value::to_raw_value};

use super::super::super::parts::Parts;
use super::super::super::replay_node::{self, Node};
use super::super::{base_plugin_v1, families};
use super::parse;
use crate::gateway::errors::GatewayResult;

const OLD: &str = "algebra_integral_base_plugin_v1";
const NEW: &str = "algebra_integral_base_plugin_v1_2";

fn book() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/data/algebra_plugin_fee_2026-12-23/base_thirdfy_reads.json"
    ))
    .unwrap()
}

async fn node(tag: &str, missing: &'static [&'static str]) -> Node {
    let rows = book()["rpc"].as_array().unwrap().clone();
    let n = replay_node::start(tag, (8453, "base_dex", "base"), rows, missing).await;
    replay_node::profile(&n, "thirdfy").await;
    n
}

async fn fee(p: &Parts, kind: &str, pool: &Value) -> GatewayResult<u16> {
    let f = families::make("thirdfy", kind).unwrap();
    let pool: Address = serde_json::from_value(pool["pool"].clone()).unwrap();
    base_plugin_v1::check(&p.ctx, f, pool, &book()["selector"]).await
}

/// Выход малого обмена token0 → token1 в текущем диапазоне (SqrtPriceMath, округления V3).
fn out(pool: &Value, fee: u16) -> U512 {
    let num = |v: &Value| v.as_str().unwrap().parse::<U512>().unwrap();
    let (price, liq) = (num(&pool["price"]), num(&pool["liquidity"]));
    let net = num(&pool["quote"]["amount"]) * U512::from(1_000_000 - u32::from(fee))
        / U512::from(1_000_000u32);
    let top = liq << 96usize;
    let next = (top * price).div_ceil(top + net * price);
    (liq * (price - next)) >> 96usize
}

/// Новый вид берёт комиссию обмена (выход = VirtualQuoter до единицы у всех трёх пулов), прежний — fee(), как раньше;
/// запросов у нового на один меньше, кругов столько же.
#[tokio::test]
async fn swap_fee_matches_the_quoter_and_costs_no_extra_call() {
    let n = node("plugin-swap-fee", &[]).await;
    let p = &n.parts;
    let pools = book()["pools"].as_array().unwrap().clone();
    assert_eq!(pools.len(), 3);
    let needed = |kind| families::required(&p.ctx, families::make("thirdfy", kind).unwrap());
    assert_eq!(needed(NEW), needed(OLD));
    // Код фабрик читается один раз на блок (solidly_classic_factory CACHE) — до счёта запросов.
    fee(p, OLD, &pools[0]).await.unwrap();
    let mut differ = 0;
    for pool in &pools {
        n.take();
        let swap = fee(p, NEW, pool).await.unwrap();
        // Два шага — две пачки; в последней вместо fee() и getCurrentFee() одна eth_simulateV1.
        assert_eq!(n.take(), (13, 2, 2), "запросы, обращения, шаги нового вида");
        let view = fee(p, OLD, pool).await.unwrap();
        assert_eq!(
            n.take(),
            (14, 2, 2),
            "запросы, обращения, шаги прежнего вида"
        );
        assert_eq!(u64::from(view), pool["fee_view"].as_u64().unwrap());
        assert_eq!(
            out(pool, swap).to_string(),
            pool["quote"]["out"].as_str().unwrap()
        );
        if swap != view {
            differ += 1;
            assert_ne!(out(pool, view), out(pool, swap));
        }
    }
    assert_eq!(differ, 1);
}

/// Узел без eth_simulateV1: пул не котируется с понятной причиной, тихой замены на fee() нет; прежний вид работает.
#[tokio::test]
async fn node_without_simulation_refuses_with_the_reason() {
    let n = node("plugin-swap-fee-blind", &["eth_simulateV1"]).await;
    let p = &n.parts;
    let pool = &book()["pools"][2];
    let err = fee(p, NEW, pool).await.unwrap_err();
    assert!(
        err.message
            .contains("проба beforeSwap: узел не ответил на eth_simulateV1"),
        "{}",
        err.message
    );
    assert!(fee(p, OLD, pool).await.is_ok());
}

/// Разбор записанного ответа: чужой блок, откат, чужой селектор — отказ; ненулевой overrideFee важнее lastFee.
#[test]
fn malformed_probe_is_refused() {
    let data = book();
    let row = data["rpc"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|r| r["method"] == "eth_simulateV1")
        .unwrap();
    let run = |v: &Value| parse(&data["selector"], &to_raw_value(v).unwrap());
    let good = run(&row["result"]).unwrap();
    assert_eq!(good.view, good.projected);
    assert_eq!(good.swap, 14902);
    let mut other = row["result"].clone();
    other[0]["parentHash"] = json!(alloy_primitives::B256::ZERO);
    assert!(run(&other).unwrap_err().contains("другом блоке"));
    let mut failed = row["result"].clone();
    failed[0]["calls"][2]["status"] = json!("0x0");
    assert!(run(&failed).unwrap_err().contains("откатился"));
    let answer = row["result"][0]["calls"][2]["returnData"].as_str().unwrap();
    let mut selector = row["result"].clone();
    selector[0]["calls"][2]["returnData"] = json!(format!("0xffffffff{}", &answer[10..]));
    assert!(run(&selector).unwrap_err().contains("селектор"));
    let mut fixed = row["result"].clone();
    fixed[0]["calls"][2]["returnData"] =
        json!(format!("{}{:064x}{}", &answer[..66], 777, &answer[130..]));
    assert_eq!(run(&fixed).unwrap().swap, 777);
    assert!(run(&json!([])).is_err());
}
