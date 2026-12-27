//! Файл: tests/asleep_same_694.rs
//! Что проверяет: решение 694 — «сменился ли пул» в круге перепроверки (pools/asleep_read.rs differs): то, что меняется от момента
//! чтения само, сменой не считается — время блока у Liquidity Book и Ekubo, комиссия THENA Fusion и V4; цена и ликвидность — считаются.
//! И П4: память сверки (check/quoter_side.rs SkipMemo) помнит ответ спящего пула только пока он спит.
//!
//! Состояния — записи lb_v21_2026-11-15, arbitrum_ekubo_2026-11-21, bsc_thena_fusion_2026-11-20, routes_2026-10-29; второе чтение
//! составлено из первого: другое время, комиссия или тик. Кто вызывает: cargo test. От чего зависит: tests/route_common.

mod route_common;

use alloy_primitives::{B256, Bytes, U256, hex};
use serde_json::{Value, json};

use arb::core::types::{EkuboData, PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::quoter_side::{SkipMemo, side_ready_memo};
use arb::venues::bsc_dex::pools::asleep_read::differs;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{abi_ekubo, load_ekubo, load_lb};
use route_common::{CAKE, CAKE_USDT_PCS, USDT, base, parts};

fn json_of(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("tests/data/{path}")).unwrap()).unwrap()
}

/// Запись с другим состоянием.
fn with(e: &Entry, f: impl FnOnce(&mut PoolState)) -> Entry {
    let mut e = e.clone();
    f(&mut e.pool.state);
    e
}

fn entry(kind: &str, state: PoolState) -> Entry {
    with(&base(kind, None, CAKE_USDT_PCS, CAKE, USDT), |s| *s = state)
}

#[test]
fn a_liquidity_book_pool_read_later_is_the_same() {
    let probe = json_of("lb_v21_2026-11-15/probe.json");
    let p = &probe["pools"][0];
    let words = |v: &[&Value]| -> Bytes {
        v.iter().flat_map(|w| w.as_str().unwrap().parse::<U256>().unwrap().to_be_bytes::<32>()).collect()
    };
    let list = |k: &str| words(&p[k].as_array().unwrap().iter().collect::<Vec<_>>());
    let answers = vec![words(&[&p["activeId"]]), list("static"), list("variable")];
    let step = p["binStep"].as_str().unwrap().parse().unwrap();
    let read = |ts: u64| PoolState::LbBin(Box::new(load_lb::decode(&answers, true, step, ts).unwrap()));
    let ts = probe["timestamp"].as_u64().unwrap();
    let e = entry("lb_v21", read(ts));
    assert!(!differs(&e, with(&e, |s| *s = read(ts + 900))), "время чтения принято за смену");
    let moved = with(&e, |s| {
        let PoolState::LbBin(d) = s else { panic!("не LB") };
        d.active_id += 1;
    });
    assert!(differs(&e, moved));
}

#[test]
fn an_ekubo_pool_read_later_is_the_same() {
    let rec = json_of("arbitrum_ekubo_2026-11-21/pools.json");
    let word = |v: &Value| B256::from_slice(&hex::decode(v.as_str().unwrap()).unwrap());
    let rec = rec.as_array().unwrap().iter().find(|r| r["key"]["config"].is_string() && r["words"].is_array()).unwrap();
    let (sqrt_ratio, tick, liquidity) = abi_ekubo::decode_state(&word(&rec["state"]));
    let span = |i: usize| rec["words"][i].as_u64().unwrap();
    let read = |ts: u64| EkuboData {
        config: word(&rec["key"]["config"]),
        sqrt_ratio,
        tick,
        liquidity,
        words: (span(0), span(1)),
        bitmap: Vec::new(),
        ticks: Vec::new(),
        mev: rec.get("mev_state").map(|v| load_ekubo::mev_state(&word(v))),
        block_ts: ts,
        native: None,
        twamm: None,
    };
    let e = entry("ekubo", PoolState::Ekubo(Box::new(read(1_795_000_000))));
    assert!(!differs(&e, with(&e, |s| *s = PoolState::Ekubo(Box::new(read(1_795_000_900))))), "время чтения принято за смену");
    let moved = EkuboData { liquidity: liquidity + 1, ..read(1_795_000_900) };
    assert!(differs(&e, with(&e, |s| *s = PoolState::Ekubo(Box::new(moved)))));
}

#[test]
fn a_fusion_pool_with_another_fee_is_the_same() {
    let rec = json_of("bsc_thena_fusion_2026-11-20/pool_0x1b9a1120a17617d8ec4dc80b921a9a1c50caef7d.json");
    let word = |k: &str, i: usize| {
        let b = hex::decode(rec[k]["result"].as_str().unwrap()).unwrap();
        U256::from_be_slice(&b[32 * i..32 * (i + 1)])
    };
    let read = |fee: u32, tick: i32| PoolState::Algebra {
        sqrt_price_x96: word("globalState()", 0),
        tick,
        liquidity: word("liquidity()", 0).to(),
        fee,
        fee_otz: None,
    };
    let (fee, tick): (u32, i32) = (word("globalState()", 2).to(), rec["tick"].as_i64().unwrap() as i32);
    let e = entry("thena_fusion", read(fee, tick));
    assert!(!differs(&e, with(&e, |s| *s = read(fee + 5, tick))), "комиссия принята за смену");
    assert!(differs(&e, with(&e, |s| *s = read(fee, tick + 1))));
}

#[tokio::test]
async fn a_woken_small_pool_is_checked_without_a_full_pass() {
    let p = parts().await;
    let r = PoolRef::Contract(CAKE_USDT_PCS);
    for (n, v) in [
        ("dex.min_pool_liquidity_usd", json!(1_000_000_000u64)), // Пул мелкий в обе стороны.
        ("check.probe_usdt", json!(20)),
        ("dex.quoter_max_diff_pct", json!(0.11)),
        ("dex.shallow_pools_per_pair", json!(15)),
    ] {
        p.ctx.settings.set(n, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
    }
    p.checks.update_pool(&r, |f| (f.quoter.buy, f.quoter.sell) = (None, None));
    let (out, _events) = tokio::sync::mpsc::channel(64);
    let (pools, memo) = (p.pools(out), SkipMemo::default());
    p.registry.update(&r, |e| e.asleep = true).unwrap();
    assert!(!side_ready_memo(&pools, &r, Some(&memo)), "спящий пул просится на сверку");
    p.registry.update(&r, |e| e.asleep = false).unwrap();
    assert!(side_ready_memo(&pools, &r, Some(&memo)), "проснувшийся ждёт полного прохода");
}
