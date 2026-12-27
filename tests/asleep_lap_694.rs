//! Файл: tests/asleep_lap_694.rs
//! Что проверяет: решение 694, П3 — круг перепроверки (pools/asleep_lap.rs) и лёгкое чтение (asleep_read.rs): кого круг называет, что он
//! ничего не пишет в реестр, сколько спрашивает и как распределяет чтения по сроку; срок не задан — ни одного запроса и одно
//! предупреждение; нет курса — не назван никто; недостоверный Algebra Integral назван, и чтение пачки вернуло ему достоверность.
//!
//! Пулы — запись tests/data/market_asleep_2026-12, CAKE — routes_2026-10-29. Составлено: прежнее состояние там, где пул «изменился»
//! (у DPP — без остатков, у CAKE — ликвидности вдвое меньше), у KOMA/WBNB встречный токен записан как USDT, и сроки. Кто вызывает: cargo test. От чего зависит: tests/asleep_common.

mod asleep_common;
mod route_common;

use std::collections::HashMap;
use std::time::Duration;

use alloy_primitives::{Bytes, U256};
use serde_json::json;

use arb::core::types::{PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::asleep_lap;
use arb::venues::bsc_dex::pools::registry::Entry;
use asleep_common::{HEAD, Stand, answers, dpp, drained, file, sleeping, stand, text, with};
use route_common::{CAKE_WBNB_PCS, WBNB_USDT_V2, parts};

fn word(v: &Bytes, i: usize) -> U256 {
    U256::from_be_slice(&v[32 * i..32 * (i + 1)])
}

/// Ответ записи на вызов без аргументов или с одним словом.
fn answer(book: &HashMap<String, Option<String>>, key: String) -> Bytes {
    book.get(&key).unwrap_or_else(|| panic!("нет в записи: {key}")).as_ref().unwrap().parse().unwrap()
}

/// Спящие V3, V4 и Infinity CL записи: цена там, где ликвидности нет.
fn holes() -> Vec<Entry> {
    let (list, book) = (file("pools.json"), answers());
    let tick = |v: &Bytes| word(v, 1).to_be_bytes::<32>()[28..].try_into().map(i32::from_be_bytes).unwrap();
    let v3 = list["v3"].as_array().unwrap().iter().map(|x| {
        let ask = |sel: &str| answer(&book, format!("{}:{sel}", text(&x["pool"])));
        let slot = ask("0x3850c7bd");
        let state = PoolState::V3 { sqrt_price_x96: word(&slot, 0), liquidity: word(&ask("0x1a686502"), 0).to(), tick: tick(&slot) };
        let r = PoolRef::Contract(text(&x["pool"]).parse().unwrap());
        let mut e = sleeping(text(&x["kind"]), Some(500), r, text(&x["coin"]), state);
        e.pool.tick_spacing = Some(word(&ask("0xd0c93a7c"), 0).to());
        e
    });
    let cl = list["cl"].as_array().unwrap().iter().map(|x| {
        let id = &text(&x["id"])[2..];
        let ask = |sel: &str| answer(&book, format!("{}:{sel}{id}", text(&x["reader"])));
        let slot = ask("0xc815641c");
        let state = PoolState::Cl {
            sqrt_price_x96: word(&slot, 0),
            tick: tick(&slot),
            liquidity: word(&ask("0xfa6793d5"), 0).to(),
            // Комиссии меняются сами: в памяти — другие, пул от этого не «сменился».
            protocol_fee: 1,
            lp_fee: 1,
        };
        let r = PoolRef::Singleton { manager: text(&x["manager"]).parse().unwrap(), id: text(&x["id"]).parse().unwrap() };
        let mut e = sleeping(text(&x["kind"]), None, r, text(&x["coin"]), state);
        e.pool.tick_spacing = Some(1); // В лёгком чтении не участвует, но вид без него не читается.
        e
    });
    v3.chain(cl).collect()
}

async fn market() -> Stand {
    let s = stand().await;
    let reader = file("pools.json")["cl"][0]["reader"].clone();
    s.p.ctx.settings.set("dex.state_view", Scope::Dex("uniswap_v4".into()), Some(reader), "тест").await.unwrap();
    s
}

/// Назван ли пул кругом (и снят с очереди).
fn named(s: &Stand, r: &PoolRef) -> bool {
    !s.p.reg.depth().held().risen().take([r].into_iter()).is_empty()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lap_names_only_the_changed_pool_and_writes_nothing() {
    let s = market().await;
    let still: Vec<Entry> = holes().into_iter().chain([dpp(0)]).collect();
    let filled = drained(dpp(1));
    for e in still.iter().chain([&filled]) {
        s.p.reg.put(e.clone());
    }
    s.head(HEAD + 1);
    let version = s.p.reg.version();
    let log = s.lap().await;
    assert_eq!(s.net.missing(), Vec::<String>::new());
    assert_eq!(s.p.reg.version(), version, "круг записал в реестр");
    let asked = s.net.asked();
    assert_eq!(asked.len(), 1, "девять пулов — одна пачка: {asked:?}");
    assert_eq!(asked[0].calls, 7 * 2 + 2 * 4);
    assert!(named(&s, &filled.pool.reference), "пополненный DPP не назван");
    for e in &still {
        assert!(!named(&s, &e.pool.reference), "не менялся, а назван: {}", e.family.id);
    }
    let d = log.data.unwrap();
    assert_eq!((&d["asleep"], &d["read"], &d["moved"], &d["named"]), (&json!(9), &json!(9), &json!(1), &json!(1)));

    // Память новее ответа круга: пул прочитан после его начала — круг его не трогает.
    s.p.reg.update(&filled.pool.reference, |e| e.synced_block = HEAD + 5).unwrap();
    let d = s.lap().await.data.unwrap();
    assert_eq!((&d["fresh"], &d["moved"]), (&json!(1), &json!(0)));
    assert!(!named(&s, &filled.pool.reference));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_term_nobody_is_asked_and_it_is_said_once() {
    let s = market().await;
    let told = || s.journal("Перепроверка спящих пулов рынка не работает: не задана dex.asleep_recheck_s");
    let wait = || tokio::time::sleep(Duration::from_millis(300));
    s.p.reg.put(drained(dpp(1)));
    s.set("bsc.pool_events_source", json!("receipts")).await;
    let t = tokio::spawn(asleep_lap::run(s.p.clone()));
    wait().await;
    assert!(told().await.is_empty(), "при receipts пулы не спят, предупреждать не о чем");
    s.set("bsc.pool_events_source", json!("ws")).await;
    wait().await;
    assert_eq!(told().await.len(), 1);
    // Срок задали и сняли — второго предупреждения нет.
    s.set(asleep_lap::EVERY, json!(3600)).await;
    s.unset(asleep_lap::EVERY).await;
    wait().await;
    t.abort();
    assert!(s.net.asked().is_empty());
    assert_eq!(told().await.len(), 1);
    assert_eq!(asleep_lap::off(&s.p.ctx).as_deref(), Some("не перепроверяется: не задана dex.asleep_recheck_s"));
    s.set(asleep_lap::EVERY, json!(900)).await;
    assert_eq!(asleep_lap::off(&s.p.ctx), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_are_spread_over_the_term() {
    let s = market().await;
    s.set("dex.load_batch", json!(2)).await; // По одному пулу в порции.
    s.set(asleep_lap::EVERY, json!(2)).await;
    let t = tokio::spawn(asleep_lap::run(s.p.clone()));
    // Первый круг после старта пуст: спящих ещё нет — ни запросов, ни записи.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let list = holes();
    for e in &list {
        s.p.reg.put(e.clone());
    }
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(s.net.asked().is_empty() && s.laps().await.is_empty(), "пустой круг что-то делал");
    while s.laps().await.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    t.abort();
    let asked = s.net.asked();
    assert_eq!(asked.len(), list.len());
    let took = asked[asked.len() - 1].at - asked[0].at;
    let even = Duration::from_secs(2) * (list.len() as u32 - 1) / list.len() as u32;
    assert!(took >= even * 8 / 10, "чтения кучей: {took:?} вместо {even:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_rate_wakes_nobody() {
    let route = std::fs::read_to_string("tests/data/routes_2026-10-29/responses.json").unwrap();
    let route: serde_json::Value = serde_json::from_str(&route).unwrap();
    let key = |r: &serde_json::Value| format!("{}:{}", text(&r["request"]["params"][0]["to"]), text(&r["request"]["params"][0]["input"]));
    let book = route["results"].as_array().unwrap().iter().map(|r| (key(r), Some(text(&r["response"]["result"]).to_string()))).collect();
    let s = with(parts().await, book).await;
    let (r, rate) = (PoolRef::Contract(CAKE_WBNB_PCS), PoolRef::Contract(WBNB_USDT_V2));
    // В памяти ликвидности меньше, чем на узле: пул изменился.
    s.p.reg.update(&r, |e| {
        let PoolState::V3 { liquidity, .. } = &mut e.pool.state else { panic!("не V3") };
        (*liquidity, e.asleep) = (*liquidity / 2, true);
    });
    s.p.reg.update(&rate, |e| e.valid = false).unwrap();
    let d = s.lap().await.data.unwrap();
    assert_eq!((&d["moved"], &d["no_rate"], &d["named"]), (&json!(1), &json!(1), &json!(0)));
    assert!(!named(&s, &r));
    s.p.reg.update(&rate, |e| e.valid = true).unwrap();
    s.lap().await;
    assert!(named(&s, &r), "курс вернулся, а пул не назван");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_sleeper_gets_its_state_back() {
    let s = market().await;
    let x = file("pools.json")["integral"][0].clone();
    let r = PoolRef::Contract(text(&x["pool"]).parse().unwrap());
    let state = PoolState::Algebra { sqrt_price_x96: U256::from(1), tick: 0, liquidity: 0, fee: 0, fee_otz: None };
    let mut e = sleeping("algebra_integral", None, r.clone(), text(&x["coin"]), state);
    e.valid = false; // Как после сбоя общего чтения комиссии (pools/per_block_integral.rs failed).
    s.p.reg.put(e.clone());
    let (mut g, mut m, mut review) = s.batch(&[e]).await;
    let d = s.lap().await.data.unwrap();
    assert_eq!((&d["invalid"], &d["named"]), (&json!(1), &json!(1)));
    assert!(s.net.asked().is_empty(), "недостоверного круг не читает");
    assert!(s.review((&mut g, &mut m, &mut review)).await);
    let e = s.entry(&r);
    assert!(e.valid, "достоверность не вернулась: {:?}", s.net.missing());
    assert!(e.asleep && !m.deep[0], "пул без ликвидности проснулся");
    assert!(matches!(e.pool.state, PoolState::Algebra { tick: 887_271, .. }), "состояние не с узла");
}
