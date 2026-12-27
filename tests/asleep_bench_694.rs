//! Файл: tests/asleep_bench_694.rs
//! Что делает: решение 694, замер (вручную, --ignored --nocapture): расчёт маршрута на записи CAKE (routes_2026-10-29) без круга
//! перепроверки и во время него — p50, p95, p99; время look на спящих, пустых и с деньгами; время порции круга.
//! Условное: 12 855 спящих — копии 51 пары записи market_asleep_2026-12 с придуманными адресами; срок круга 10 с вместо 900, чтобы
//! нагрузка была не меньше живой; узел — на той же машине. Кто вызывает: человек или workflow. От чего зависит: tests/asleep_common.

mod asleep_common;
mod route_common;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Asset, PoolRef, PoolState, Side, TokenTaxes};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{asleep_judge, asleep_lap, asleep_read, depth};
use arb::venues::bsc_dex::quote::{Quoting, routing};
use asleep_common::{HEAD, answers, file, text, with};
use route_common::{CAKE, USDT, base, parts};

const ASLEEP: usize = 12_855;
const QUOTES: usize = 2_000;

/// Покупка CAKE, как в tests/bsc_dex_quote_cpu_depth.rs.
fn input(q: &Quoting) -> routing::Input {
    let zero = TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO };
    routing::Input {
        asset: Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) },
        side: Side::Buy,
        qty: Decimal::from(5_000),
        coin: CAKE,
        usdt: USDT,
        taxes: zero,
        coin_dec: 18,
        usdt_dec: 18,
        entries: q.reg.by_pair(CAKE, USDT),
        mids: q.mids.active(&q.ctx).into_iter().map(|m| (m, 18)).collect(),
        gas: U256::from(1_000_000_000u64),
        usdt_ticker: "USDT".into(),
        smart: false,
    }
}

async fn quotes(q: &Quoting, what: &str) {
    let mut v = Vec::with_capacity(QUOTES);
    for _ in 0..QUOTES {
        let from = Instant::now();
        assert!(routing::run(q.clone(), input(q)).await.is_ok(), "маршрута нет");
        v.push(from.elapsed());
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    v.sort();
    let at = |p: usize| v[QUOTES * p / 100];
    eprintln!("694 замер: расчёт {what}: p50 {:?}, p95 {:?}, p99 {:?}", at(50), at(95), at(99));
}

/// Спящие: копии записанных пар и ответы узла на них.
fn sleepers() -> (Vec<Entry>, HashMap<String, Option<String>>) {
    let (list, book) = (file("pools.json"), answers());
    let real: Vec<(Address, String)> = list["v2"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| (text(&x[1]).parse().unwrap(), book[&format!("{}:0x0902f1ac", text(&x[0]))].clone().unwrap()))
        .collect();
    let word = |v: &str, i: usize| U256::from_str_radix(&v[2 + 64 * i..66 + 64 * i], 16).unwrap();
    let mut out = HashMap::new();
    let make = |n: usize| {
        let (coin, raw) = &real[n % real.len()];
        let pool = Address::from_word(U256::from(0xa_0000_0000u64 + n as u64).into());
        out.insert(format!("{pool:#x}:0x0902f1ac"), Some(raw.clone()));
        let mut e = base("pancakeswap_v2", Some(2500), pool, *coin, USDT);
        e.pool.state = PoolState::V2 { reserve0: word(raw, 0), reserve1: word(raw, 1) };
        (e.asleep, e.synced_block) = (true, HEAD - 1);
        e
    };
    ((0..ASLEEP).map(make).collect(), out)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "замер, запускается вручную: cargo test --release --test asleep_bench_694 -- --ignored --nocapture"]
async fn quotes_with_and_without_the_lap() {
    let (list, book) = sleepers();
    let s = with(parts().await, book).await;
    for e in &list {
        s.p.tokens.remember_decimals(e.coin, 18);
        s.p.reg.put(e.clone());
    }
    let q = s.parts.quoting();
    quotes(&q, "до круга").await;
    s.set(asleep_lap::EVERY, json!(10)).await;
    let t = tokio::spawn(asleep_lap::run(s.p.clone()));
    s.net.asked();
    quotes(&q, "во время круга").await;
    let asked = s.net.asked();
    eprintln!("694 замер: за это время запросов {}, вызовов в них {}", asked.len(), asked.iter().map(|a| a.calls).sum::<usize>());
    t.abort();
    quotes(&q, "после круга").await;

    let part: Vec<Arc<Entry>> = list.iter().take(50).map(|e| s.p.reg.entry(&e.pool.reference).unwrap()).collect();
    let from = Instant::now();
    assert!(asleep_read::changed(&s.p, &part, HEAD).await.iter().all(|r| matches!(r, Ok(false))));
    let read = from.elapsed();
    let from = Instant::now();
    for e in &part {
        let _ = depth::judge(&s.p, &e.pool.reference).await;
    }
    eprintln!("694 замер: порция 50 пулов: чтение и сравнение {read:?}, вердикты {:?}", from.elapsed());

    // Одна пачка: 232 спящих, по 4–5 пулов на пару.
    let n = 232;
    let batch: Vec<Entry> = list.into_iter().take(n).collect();
    let mine: HashSet<PoolRef> = batch.iter().map(|e| e.pool.reference.clone()).collect();
    s.p.reg.retain(|e| mine.contains(&e.pool.reference));
    for (what, rich, min) in [("пустых", false, 1), ("глубоких", true, 1), ("мелких, отбор 15 на пару", true, 1_000_000_000u64)] {
        for (k, v) in [
            ("dex.min_pool_liquidity_usd", json!(min)),
            ("dex.shallow_pools_per_pair", json!(15)),
            ("check.probe_usdt", json!(20)),
            ("dex.quoter_max_diff_pct", json!(0.11)),
        ] {
            s.set(k, v).await;
        }
        let (_g, m, _r) = s.batch(&batch).await;
        for round in 0..3u64 {
            // Каждый блок состояние новое: память глубины не помогает.
            for e in &batch {
                let r: &PoolRef = &e.pool.reference;
                let PoolState::V2 { reserve0, reserve1 } = e.pool.state else { panic!("не V2") };
                let k = U256::from(if rich { 1 } else { 0 });
                let state = PoolState::V2 { reserve0: reserve0 * k + U256::from(round) * k, reserve1: reserve1 * k };
                s.p.reg.update(r, |x| (x.pool.state, x.synced_block) = (state, HEAD + round));
            }
            let from = Instant::now();
            asleep_judge::look(&s.p, &m, HEAD + round).await;
            eprintln!("694 замер: look на {n} спящих ({what}): {:?}", from.elapsed());
        }
    }
}
