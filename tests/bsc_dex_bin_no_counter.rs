//! Файл: tests/bsc_dex_bin_no_counter.rs
//! Что делает: находка аудита settle-pools-fix4 (п. 1) — Infinity Bin, пара без встречного токена записи (промежуточная
//! монета, граф DEX ↔ DEX). Раньше load.rs всегда собирал load_bin::Depth { usdt_is_y: usdt == token1, decimals usdt },
//! а usdt_value тогда считал стоимость в единицах token0 и делил на decimals ЧУЖОЙ монеты (Base: USDC 6 знаков против
//! 18 у токена — ×10¹²). Теперь Depth = None (как LB): обе стороны читаются до конца пула, проверка «прочитано мало»
//! (off_map_bins.rs verdict) у такой пары не действует — Keep.
//! Данные: НАСТОЯЩИЕ бины пула BTC.b/WBNB 0x717d…073d (tests/data/lb_v21_2026-11-15, probe.json), прочитанные НАСТОЯЩИМ
//! загрузчиком полосы (load_lb::load → load_lb_bins::band) у узла на записи (tests/lb_node), со встречным WBNB = Y,
//! dex.bin_depth_usd = 0,5 (полоса (0, 8399784): вниз до конца пула, вверх 0,51 WBNB). Бины переложены в запись вида
//! Infinity Bin (PoolState::Bin, X = token0 = BTC.b — как у Infinity Bin, currency0 < currency1): записанных состояний
//! Infinity Bin с резервами бинов в tests/data нет (README settle_2026-11-17: узел хранит ~128 блоков).
//! Случаи: встречный WBNB (token1) — оценка есть, Keep при 0,5 и Reread при 2 (как у LB, случай 2 теста 332);
//! встречный — USDT другой пары записи (USDC/USDT, decimals 18, в паре его нет) — Keep при любом пороге (до правки:
//! стоимость BTC.b (8 знаков) делилась на 10¹⁸ → почти 0 → Reread на каждом событии).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/native_common (ctx, entry), tests/lb_node (узел на записи),
//! arb::venues::bsc_dex::pools::{off_map_bins, load_lb}, arb::venues::bsc_dex::tokens.
//! Настройки теста: узел (lb_node::attach), dex.bin_depth_usd [bsc_dex], dex.bin_reread_left_pct [DEX infinity bin].

mod lb_node;
mod native_common;

use alloy_primitives::Address;
use serde_json::{Value, json};

use arb::core::types::{PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::off_map_bins::{SETTING, Verdict, verdict};
use arb::venues::bsc_dex::pools::registry::Registry;
use arb::venues::bsc_dex::pools::{bin_depth, load_lb};
use arb::venues::bsc_dex::tokens::Tokens;
use lb_node::addr;

const USDC_USDT: &str = "0xaec97c3465d83b1952c3a251036df88a635c060c";
const BTCB_WBNB: &str = "0x717d06b4d8bc6b71d5a2c45d8cc417930aec073d";

async fn set(c: &Ctx, name: &str, scope: Scope, v: Option<Value>) {
    c.settings.set(name, scope, v, "тест").await.unwrap();
}

async fn depth(c: &Ctx, v: Value) {
    let s = Scope::Venue("bsc_dex".into());
    set(c, "dex.bin_depth_usd", s, Some(v)).await;
}

/// Встречный токен записи вне пары Infinity Bin — проверка полосы не действует; в паре — действует как раньше.
#[tokio::test]
async fn infinity_bin_counter_not_in_pair_keeps() {
    let c = native_common::ctx("bin-no-counter").await;
    let url = lb_node::node(vec![lb_node::rec("probe.json")]).await;
    lb_node::attach(&c, &url).await;
    let probe = lb_node::rec("probe.json");
    let t = Tokens::default();
    for p in probe.pools.values() {
        let d = |k: &str| p[k].as_str().unwrap().parse::<u8>().unwrap();
        t.remember_decimals(addr(&p["tokenX"]), d("decimalsX"));
        t.remember_decimals(addr(&p["tokenY"]), d("decimalsY"));
    }
    let a: Address = BTCB_WBNB.parse().unwrap();
    let p = &probe.pools[&a];
    let (btcb, wbnb) = (addr(&p["tokenX"]), addr(&p["tokenY"]));
    assert!(btcb < wbnb, "X = token0, как у Infinity Bin");
    let usdt = addr(&probe.pools[&USDC_USDT.parse::<Address>().unwrap()]["tokenY"]);
    depth(&c, json!("0.5")).await;
    // Аудит pools g–o, п. 3: расчётная монета теста = встречный WBNB записи (порог 1 в 1, lb_node::settle_as).
    lb_node::settle_as(&c, &t, wbnb).await;
    let reg = Registry::default();
    let (state, bins) = load_lb::load(&c, &t, &reg, a, (btcb, wbnb), wbnb, probe.block)
        .await
        .unwrap();
    assert_eq!(bins.range, (0, 8_399_784));
    let PoolState::LbBin(d) = state else {
        panic!("не LB")
    };
    let mut e = native_common::entry("pancakeswap_infinity_bin", None);
    e.pool.reference = PoolRef::Contract(a);
    e.pool.token0 = btcb;
    e.pool.token1 = wbnb;
    e.pool.bin_step = Some(p["binStep"].as_str().unwrap().parse().unwrap());
    e.pool.state = PoolState::Bin {
        active_id: d.active_id,
        protocol_fee: 0,
        lp_fee: 0,
    };
    e.bins = Some(bins);
    let inf = Scope::Dex("pancakeswap_infinity_bin".into());
    set(&c, SETTING, inf, Some(json!(50))).await;
    // Встречный WBNB = token1 = Y: оценка в WBNB, как у LB.
    e.usdt = wbnb;
    e.coin = btcb;
    assert_eq!(
        verdict(&c, &e, Some(18), bin_depth::known(&c, &t, &reg, e.usdt)),
        Verdict::Keep
    );
    depth(&c, json!(2)).await;
    assert_eq!(
        verdict(&c, &e, Some(18), bin_depth::known(&c, &t, &reg, e.usdt)),
        Verdict::Reread
    );
    // Встречный USDT вне пары: оценки нет (загрузчик читает до конца пула) — Keep при любом пороге.
    e.usdt = usdt;
    assert_eq!(
        verdict(&c, &e, Some(18), bin_depth::known(&c, &t, &reg, e.usdt)),
        Verdict::Keep
    );
    depth(&c, json!("0.5")).await;
    assert_eq!(
        verdict(&c, &e, Some(18), bin_depth::known(&c, &t, &reg, e.usdt)),
        Verdict::Keep
    );
}
