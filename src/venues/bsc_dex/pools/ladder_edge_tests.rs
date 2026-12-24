//! Файл: venues/bsc_dex/pools/ladder_edge_tests.rs
//! Что делает: решение 620 (К19) — край лесенки на записи tests/data/ladder_edge_620 (Base iZiSwap, BSC Metric; два узла):
//! 1. ответ края — точный ответ на вход «сколько взял» у семи пулов в обе стороны;
//! 2. фоновое чтение: лесенка Metric кончается на крае пула, а не на прошлой ступени; у iZiSwap отрезок до края предел
//!    уплотнения проверить не дал — лесенка прежняя; без dex.pmm_ladder_refine_points — прежняя;
//! 3. чтение перед сделкой: те же точки одним шагом и двумя обращениями.
//!
//! Кто вызывает: cargo test. От чего зависит: replay_node.rs, load_metric_ladder.rs. Настройки: нет.

use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

use super::super::super::quote::virtual_quoter;
use super::super::super::replay_node::{self, Node};
use super::super::load_metric_ladder::{Quoter, read_with};
use super::super::{discover::Found, families, load, load_metric, order_read};
use crate::core::types::{Asset, LadderPoint, PoolRef};
use crate::settings::scope::Scope;

/// Запись сети: (данные, площадка, сеть, расчётная монета, монета, id и вид DEX).
fn net(name: &str) -> (Value, [&'static str; 7]) {
    let (text, at) = match name {
        "base" => (
            include_str!("../../../../tests/data/ladder_edge_620/base.json"),
            [
                "base_dex",
                "base",
                "USDC",
                "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
                "0x4200000000000000000000000000000000000006",
                "iziswap-base",
                "iziswap",
            ],
        ),
        _ => (
            include_str!("../../../../tests/data/ladder_edge_620/bsc.json"),
            [
                "bsc_dex",
                "bsc",
                "USDT",
                "0x55d398326f99059ff775485246999027b3197955",
                "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
                "metric-bsc",
                "metric_omm",
            ],
        ),
    };
    (serde_json::from_str(text).unwrap(), at)
}

fn quoter(func: &str) -> Quoter {
    let izi = func == "quoteIzi";
    Quoter {
        name: "запись",
        func: if izi { "quoteIzi" } else { "quoteMetric" },
        data: if izi { virtual_quoter::data_izi } else { virtual_quoter::data_metric },
    }
}

fn num(v: &Value) -> U256 {
    U256::from_str_radix(v.as_str().unwrap(), 10).unwrap()
}

fn raw(v: &Value) -> Vec<u8> {
    alloy_primitives::hex::decode(v["raw"].as_str().unwrap()).unwrap()
}

/// Точки стороны `i` из записи.
fn want(p: &Value, i: usize) -> Vec<LadderPoint> {
    let one = |x: &Value| LadderPoint { amount_in: num(&x[0]), amount_out: num(&x[1]) };
    p["points"][i].as_array().unwrap().iter().map(one).collect()
}

/// Узел записи; `refine` — задать ли предел уплотнения.
async fn node(tag: &str, name: &str, refine: bool) -> (Node, Value, [&'static str; 7]) {
    let (v, at) = net(name);
    let p = v["pools"][0].clone();
    let pool: Address = p["pool"].as_str().unwrap().parse().unwrap();
    let q = quoter(p["func"].as_str().unwrap());
    let (to, code) = (virtual_quoter::address(), virtual_quoter::runtime().unwrap());
    let block = format!("{:#x}", v["block"].as_u64().unwrap());
    let rows = p["answers"].as_array().unwrap().iter().map(|a| {
        let data = (q.data)(pool, a["zero"].as_bool().unwrap(), num(&a["amount"]));
        let params = json!([{ "to": to, "input": data }, block, { to.to_string(): { "code": code } }]);
        json!({ "method": "eth_call", "params": params, "result": a["raw"] })
    });
    let n = replay_node::start(tag, (v["chain"].as_u64().unwrap(), at[0], at[1]), rows.collect(), &[]).await;
    let own = Scope::Venue(at[0].into());
    n.set("venue.quote_asset", own.clone(), json!(at[2])).await;
    n.set("dex.quoter_max_diff_pct", own, v["limit"].clone()).await;
    let dex = Scope::Dex(at[5].into());
    let steps: Vec<String> = p["ladder_usd"].as_array().unwrap().iter().map(|x| x.to_string()).collect();
    n.set("dex.pmm_ladder_usd", dex.clone(), json!(steps)).await;
    if refine {
        n.set("dex.pmm_ladder_refine_points", dex, p["budget"].clone()).await;
    }
    let asset = |ticker: &str, a: &str| Asset { chain: None, ticker: ticker.into(), contract: Some(a.parse().unwrap()) };
    n.parts.tokens.set(&[asset(at[2], at[3]), asset("ETH", at[4])]);
    n.parts.tokens.remember_decimals(at[3].parse().unwrap(), p["decimals"].as_u64().unwrap() as u8);
    n.parts.tokens.remember_decimals(at[4].parse().unwrap(), 18);
    (n, v, at)
}

async fn read(n: &Node, v: &Value, at: &[&'static str; 7]) -> super::Sides {
    let p = &v["pools"][0];
    let (quote, coin) = (at[3].parse().unwrap(), at[4].parse().unwrap());
    let token0 = if p["quote_zero"].as_bool().unwrap() { quote } else { coin };
    let pool = p["pool"].as_str().unwrap().parse().unwrap();
    let tag = json!(format!("{:#x}", v["block"].as_u64().unwrap()));
    let q = quoter(p["func"].as_str().unwrap());
    let x = &n.parts;
    read_with(&x.ctx, &x.tokens, &x.registry, at[5], pool, coin, quote, token0, &tag, q).await.unwrap()
}

#[test]
fn edge_answer_is_the_exact_answer_for_the_taken_amount() {
    let mut n = 0;
    for name in ["base", "bsc"] {
        for e in net(name).0["edges"].as_array().unwrap() {
            let [cut, full] = [0, 1].map(|i| virtual_quoter::taken(&raw(&e["answers"][i])).unwrap());
            assert!(cut.0 < num(&e["answers"][0]["amount"]), "{name}: край не достигнут");
            assert_eq!(cut.0, num(&e["answers"][1]["amount"]));
            assert_eq!(cut, full, "{name} {}", e["pool"]);
            n += 1;
        }
    }
    assert_eq!(n, 13, "семь пулов, у одного сторона откатывает сумму сама");
}

#[tokio::test]
async fn ladder_ends_at_the_pool_edge_and_the_order_reading_is_one_step() {
    // Счёт (запросов, обращений, шагов) перед сделкой.
    for (name, order) in [("bsc", (8, 2, 1)), ("base", (36, 2, 1))] {
        let (n, v, at) = node(&format!("edge-{name}"), name, true).await;
        let p = &v["pools"][0];
        n.take();
        let got = read(&n, &v, &at).await;
        let count = n.take();
        assert_eq!(got, (want(p, 0), want(p, 1)), "{name}");
        let (end, step) = (got.0.last().unwrap().amount_in, num(&p["last_step"]));
        if name == "bsc" {
            // 4 ступени и 3 середины на сторону; без края было бы 11 запросов и те же 6 обращений.
            assert_eq!(count, (14, 6, 6), "фон");
            assert_eq!(end, num(&p["edge"]), "лесенка — до края пула");
        } else {
            assert_eq!(end, step, "непроверенный отрезок до края отброшен");
        }
        // Перед сделкой: запись реестра с фоновой лесенкой — те же входы на блоке сделки.
        let (quote, coin): (Address, Address) = (at[3].parse().unwrap(), at[4].parse().unwrap());
        let pair = (quote.min(coin), quote.max(coin));
        let found = Found {
            family: families::make(at[5], at[6]).unwrap(),
            reference: PoolRef::Contract(p["pool"].as_str().unwrap().parse().unwrap()),
            token0: pair.0,
            token1: pair.1,
            coin,
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            key: None,
            hooks: None,
        };
        let state = load_metric::state(pair, coin, pair.0, Some(1), got.0.clone(), got.1.clone());
        let loaded = load::Loaded { state, ticks: None, bins: None, fee_pips: None };
        let block = v["block"].as_u64().unwrap();
        n.parts.registry.put(load::built(&n.parts.ctx, &found, "ETH", quote, block, loaded));
        n.take();
        let again = order_read::order(&n.parts.ctx, read(&n, &v, &at)).await;
        assert_eq!(n.take(), order, "{name}: перед сделкой");
        assert_eq!(again, got, "{name}: тот же блок — те же точки");
        // Фоновое чтение с записью в реестре — прежним путём.
        assert_eq!(read(&n, &v, &at).await, got);
        assert_eq!(n.take(), count);
    }
}

#[tokio::test]
async fn without_the_refine_limit_the_ladder_is_as_before() {
    let (n, v, at) = node("edge-off", "bsc", false).await;
    let got = read(&n, &v, &at).await;
    assert_eq!(got.0.last().unwrap().amount_in, num(&v["pools"][0]["last_step"]));
}
