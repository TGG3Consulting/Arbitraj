//! Файл: tests/asleep_review_694.rs
//! Что проверяет: решение 694 — путь спящего пула рынка от круга до пробуждения (pools/asleep_lap.rs → depth_review.rs run):
//! - цена CAKE/USDT ушла обменом, добавления ликвидности не было, — круг назвал, пачка перечитала с картой тиков, пул бодрствует;
//! - DODO DPP пополнили — то же; событий у него нет никаких;
//! - по памяти пул глубокий, а на узле денег уже нет — спит дальше, состояние в реестре с узла;
//! - узел отстал от сети — порция не читается, причина в итоге круга;
//! - ответ круга старше записи — свежее состояние остаётся, и узел о нём больше не спрашивают;
//! - названо больше dex.load_batch / 2 — за один пересмотр просыпается не больше, остаток доходит следующими.
//!
//! CAKE: в памяти блок 130521896, на узле 130556914 — две записи одного пула (tests/data/routes_2026-10-29 и -30). Условное: пул до
//! чтения помечен спящим без ликвидности; DPP «без остатков» составлен из записи market_asleep_2026-12.
//! Кто вызывает: cargo test. От чего зависит: tests/asleep_common.

mod asleep_common;
mod route_common;

use std::collections::HashMap;

use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

use arb::core::types::{PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::asleep_read;
use arb::venues::bsc_dex::pools::ticks::TickMap;
use asleep_common::{HEAD, dpp, drained, file, sleeping, stand, text, with};
use route_common::{CAKE_USDT_PCS, parts, parts_from};

/// Книга ответов записи маршрута.
fn route(dir: &str) -> HashMap<String, Option<String>> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/responses.json")).unwrap()).unwrap();
    let one = |r: &Value| {
        let ask = &r["request"]["params"][0];
        (format!("{}:{}", text(&ask["to"]), text(&ask["input"])), Some(text(&r["response"]["result"]).to_string()))
    };
    v["results"].as_array().unwrap().iter().map(one).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_price_wakes_the_pool_without_a_mint() {
    const NEW: &str = "tests/data/routes_2026-10-30";
    let calls: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/routes_2026-10-29/calls.json").unwrap()).unwrap();
    let s = with(parts().await, route(NEW)).await;
    let lens = calls["contracts"]["pcs_tick_lens"].clone();
    s.p.ctx.settings.set("dex.tick_lens", Scope::Dex("pancakeswap_v3".into()), Some(lens), "тест").await.unwrap();
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    s.p.reg.update(&r, |e| {
        let PoolState::V3 { liquidity, .. } = &mut e.pool.state else { panic!("не V3") };
        *liquidity = 0;
        let map = e.ticks.as_ref().unwrap();
        e.ticks = Some(TickMap { spacing: map.spacing, ticks: Default::default(), words: map.words });
        e.asleep = true;
    });
    let (mut g, mut m, mut review) = s.batch(&[s.entry(&r)]).await;
    assert!(!s.review((&mut g, &mut m, &mut review)).await, "пересмотр без сигнала");
    s.lap().await;
    assert!(s.review((&mut g, &mut m, &mut review)).await, "круг не дал сигнала");

    let (e, want) = (s.entry(&r), parts_from(NEW).await.registry.get(&r).unwrap());
    assert_eq!(s.net.missing(), Vec::<String>::new());
    assert!(m.deep[0] && !e.asleep && e.valid);
    assert_eq!(e.pool.state, want.pool.state);
    assert_eq!(e.ticks.unwrap().ticks, want.ticks.unwrap().ticks, "карта тиков не с узла");
    assert_eq!((g.full.as_ref().map(|x| x.1.clone()), g.liquidity.is_none()), (Some(vec![0]), true), "подписка не полная");
    assert_eq!(s.p.reg.depth().held().risen().woken(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refilled_dpp_wakes() {
    let s = stand().await;
    let full = dpp(1);
    let e = drained(full.clone());
    s.p.reg.put(e.clone());
    let (mut g, mut m, mut review) = s.batch(&[e]).await;
    s.lap().await;
    assert!(s.review((&mut g, &mut m, &mut review)).await);
    let e = s.entry(&full.pool.reference);
    assert!(m.deep[0] && !e.asleep && e.pool.state == full.pool.state);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deep_by_memory_but_dry_on_the_node_keeps_sleeping() {
    let s = stand().await;
    let e = dpp(1);
    let (a, data) = arb::venues::bsc_dex::pools::load_dodo::calls(e.pool.reference.address())[0].clone();
    let key = format!("{a:#x}:{data}");
    // Слова B и Q ответа getPMMStateForCall — нули: резервы вывели, а событий бот во сне не слышит.
    let mut raw = asleep_common::answers()[&key].clone().unwrap();
    raw.replace_range(2 + 64 * 2..2 + 64 * 4, &"0".repeat(128));
    s.net.put(key, Some(raw));
    s.p.reg.put(e.clone());
    let (mut g, mut m, mut review) = s.batch(std::slice::from_ref(&e)).await;
    let d = s.lap().await.data.unwrap();
    assert_eq!((&d["deep"], &d["moved"], &d["named"]), (&json!(1), &json!(1), &json!(1)));
    assert!(s.review((&mut g, &mut m, &mut review)).await);
    let now = s.entry(&e.pool.reference);
    assert!(!m.deep[0] && now.asleep && now.valid && g.full.is_none(), "проснулся пустой пул");
    assert_eq!(now.pool.state, drained(e).pool.state, "состояние не с узла");
    assert!(!s.review((&mut g, &mut m, &mut review)).await, "пул просят снова в том же круге");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lagging_node_is_not_asked() {
    let s = stand().await;
    s.p.reg.put(drained(dpp(1)));
    s.set("feed.max_block_age_ms", json!(1)).await;
    let log = s.lap().await;
    let d = log.data.unwrap();
    assert_eq!((&d["failed"], &d["read"], &d["named"]), (&json!(1), &json!(0), &json!(0)));
    assert!(log.message.contains("не прочитано 1, первая причина: Блок"), "{}", log.message);
    assert!(s.net.asked().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_answer_does_not_replace_a_newer_state() {
    let s = stand().await;
    let full = dpp(1);
    let old = drained(full.clone());
    // Пока круг читал, запись сменилась и ушла вперёд головы бота; денег в пуле по-прежнему нет.
    let mut newer = old.clone();
    let PoolState::Pmm(d) = &mut newer.pool.state else { panic!("не DODO") };
    d.q = U256::from(1);
    newer.synced_block = HEAD + 3;
    s.p.reg.put(newer.clone());
    let got = asleep_read::changed(&s.p, &[std::sync::Arc::new(old)], HEAD).await;
    assert!(got[0].as_ref().is_ok_and(|x| *x));
    assert_eq!(s.entry(&full.pool.reference).pool.state, newer.pool.state, "ответ круга затёр запись");

    // Пул назван, но память новее головы: чтение дало бы не больше, чем бот знает.
    let (mut g, mut m, mut review) = s.batch(std::slice::from_ref(&newer)).await;
    s.net.asked();
    let risen = s.p.reg.depth().held().risen().clone();
    risen.add([full.pool.reference.clone()]);
    risen.announce();
    assert!(s.review((&mut g, &mut m, &mut review)).await);
    assert!(s.net.asked().is_empty(), "пул прочитан на блоке старее записи");
    let e = s.entry(&full.pool.reference);
    assert_eq!((e.pool.state, e.synced_block, e.asleep), (newer.pool.state, HEAD + 3, true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_group_wakes_in_parts() {
    let s = stand().await;
    s.set("dex.load_batch", json!(40)).await; // 20 пулов за пересмотр.
    let zero = PoolState::V2 { reserve0: U256::ZERO, reserve1: U256::ZERO };
    let list: Vec<_> = file("pools.json")["v2"]
        .as_array()
        .unwrap()
        .iter()
        .take(50)
        .map(|x| {
            let pool: Address = text(&x[0]).parse().unwrap();
            sleeping("pancakeswap_v2", Some(2500), PoolRef::Contract(pool), text(&x[1]), zero.clone())
        })
        .collect();
    for e in &list {
        s.p.reg.put(e.clone());
    }
    let (mut g, mut m, mut review) = s.batch(&list).await;
    let risen = s.p.reg.depth().held().risen().clone();
    risen.add(list.iter().map(|e| e.pool.reference.clone()));
    risen.announce();
    let mut awake = Vec::new();
    while s.review((&mut g, &mut m, &mut review)).await {
        awake.push(m.deep.iter().filter(|d| **d).count());
    }
    assert_eq!(awake, [20, 40, 50], "просыпались не частями или не все");
    assert_eq!(s.net.missing(), Vec::<String>::new());
    assert!(g.liquidity.is_none(), "проснувшиеся остались в подписке «только ликвидность»");
}
