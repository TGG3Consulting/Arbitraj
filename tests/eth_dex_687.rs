//! Файл: tests/eth_dex_687.rs
//! Что проверяет: решение 687 — пулы Ethereum, которые бот видел, но не брал:
//! - id индексатора «ядро-PoolId» (Ekubo, запись tests/data/arbitrum_ekubo_2026-11-21) и «контроллер-номер» (Carbon) приводятся
//!   к PoolId; прочие id — как были;
//! - строки со встречной нативной монетой: Uniswap V4 и Infinity — при dex.v4_native_exec = да, Ekubo — всегда, V3 — никогда;
//! - EulerSwap, Stabull и Maverick V1 (состояние — лесенка ответов квотера) котируются и дают глубину в обе стороны;
//! - Aqua читается по одному, а не пакетом V2.
//!
//! Дополнение (полный проход по DEX):
//! - Cypher V4 и Theorem с лесенкой ответов квотера не считаются пустыми;
//! - курс до обёртки — по середине пулов: один пул с испорченной ценой его не задаёт;
//! - dex.history_from_block разрешает историю только своей DEX.
//!
//! От чего зависит: directory/gt_parse.rs, pools/{v4_native_gate, families, load_batch, load_metric}.rs, quote/{pool_quote,
//! depth_band}.rs, tests/route_common.

mod route_common;

use alloy_primitives::{Address, B256, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{LadderPoint, PoolKind, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::directory::gt_parse::{self, pool_id};
use arb::venues::bsc_dex::pools::v4_native_gate::{SWITCH, native_dir};
use arb::venues::bsc_dex::pools::{carbon, families, history_gate, load_batch, load_metric};
use arb::venues::bsc_dex::quote::{depth_band, emptiness, pool_quote, rate};

const CORE: &str = "0x00000000000014aa86c5d3c41765bb24e11bd701";
const KINDS: [&str; 8] = [
    "eulerswap_v1",
    "eulerswap_v2",
    "eulerswap_v1_module",
    "eulerswap_v2_module",
    "stabull",
    "stabull_module",
    "maverick_v1",
    "maverick_v1_module",
];

#[test]
fn indexer_ids_become_pool_ids() {
    let pages: Value = serde_json::from_str(
        &std::fs::read_to_string("tests/data/arbitrum_ekubo_2026-11-21/gt_pools.json").unwrap(),
    )
    .unwrap();
    let mut n = 0;
    for page in pages.as_array().unwrap() {
        // Запись снята без include: токены included — из id токенов той же записи («сеть_адрес»).
        let mut raw: Value = serde_json::from_str(page["body"].as_str().unwrap()).unwrap();
        let tokens: Vec<Value> = raw["data"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| ["base_token", "quote_token"].map(|k| r["relationships"][k]["data"]["id"].as_str().unwrap()))
            .map(|id| json!({"id": id, "type": "token", "attributes": {"address": id.rsplit_once('_').unwrap().1, "symbol": "T"}}))
            .collect();
        raw["included"] = json!(tokens);
        let rows = gt_parse::pools(&raw.to_string()).unwrap();
        for (r, p) in raw["data"].as_array().unwrap().iter().zip(rows) {
            let id = r["attributes"]["address"].as_str().unwrap().to_lowercase();
            let Some(tail) = id.strip_prefix(CORE) else { continue };
            assert_eq!(p.pool, tail[1..], "часть после ядра");
            assert!(p.pool.parse::<B256>().is_ok(), "{}", p.pool);
            n += 1;
        }
    }
    assert!(n > 0, "в записи есть пулы Ekubo");
    // Carbon Ethereum, строка BNT/USDC справочника 26.12.2026.
    assert_eq!(
        pool_id("0xC537e898CD774e2dCBa3B14Ea6f34C93d5eA45e1-7"),
        format!("{}", carbon::pair_id(7))
    );
    for same in [
        "0x1f98431c8ad98523631ae4a59f267346ea31f984",
        "0x4c4b2f5b0e2b8f3f1d4b9a1c2d3e4f5061728394a5b6c7d8e9f0a1b2c3d4e5f6",
        "0x1f9840a85d5af5bf1d1762f925bdaddc4201f984-0",
        "0x1f9840a85d5af5bf1d1762f925bdaddc4201f984-pool",
        "stable-7",
    ] {
        assert_eq!(pool_id(same), same);
    }
}

#[tokio::test]
async fn native_rows_are_taken_by_kind_and_switch() {
    let ctx = route_common::ctx().await;
    let wrapped = Address::repeat_byte(0x77);
    let set = async |name: &str, scope: Scope, v: Value| {
        ctx.settings.set(name, scope, Some(v), "тест").await.unwrap();
    };
    set("dex.native_wrapped", Scope::Venue("bsc_dex".into()), json!(format!("{wrapped:#x}"))).await;
    for (id, kind) in [("t-v4", "uniswap_v4"), ("t-ekubo", "ekubo"), ("t-v3", "uniswap_v3")] {
        set("dex.kind", Scope::Dex(id.into()), json!(kind)).await;
    }
    assert_eq!(native_dir(&ctx, "t-v4"), None, "без включателя — как раньше");
    assert_eq!(native_dir(&ctx, "t-ekubo"), Some(wrapped));
    set(SWITCH, Scope::Dex("t-v4".into()), json!(true)).await;
    set(SWITCH, Scope::Dex("t-v3".into()), json!(true)).await;
    assert_eq!(native_dir(&ctx, "t-v4"), Some(wrapped));
    assert_eq!(native_dir(&ctx, "t-v3"), None, "у V3 нативной монеты в паре нет");
    assert_eq!(native_dir(&ctx, "t-нет"), None);
}

/// Ступени «вход → выход» по цене num / den с падением на тысячную долю за ступень.
fn ladder(inputs: [u64; 3], num: u64, den: u64) -> Vec<LadderPoint> {
    let point = |(i, x): (usize, u64)| LadderPoint {
        amount_in: U256::from(x),
        amount_out: U256::from(x * num / den * (1000 - i as u64) / 1000),
    };
    inputs.into_iter().enumerate().map(point).collect()
}

#[tokio::test]
async fn ladder_kinds_are_quoted_and_have_depth() {
    let ctx = route_common::ctx().await;
    let (coin, cash) = (Address::repeat_byte(0x11), Address::repeat_byte(0x22));
    for kind in KINDS {
        assert_eq!(families::make(kind, kind).unwrap().kind, PoolKind::OraclePmm, "{kind}");
        let mut e = route_common::base(kind, None, Address::repeat_byte(0x33), coin, cash);
        // 2 единицы расчётной за монету: покупка — вход расчётной, продажа — вход монеты.
        let bought = ladder([2_000_000, 20_000_000, 200_000_000], 1, 2);
        let sold = ladder([1_000_000, 10_000_000, 100_000_000], 2, 1);
        e.pool.state = load_metric::state((coin, cash), coin, coin, Some(0), bought, sold);
        assert!(matches!(e.pool.state, PoolState::OraclePmm(_)));
        assert!(!emptiness::empty(&e), "{kind}: лесенка есть — пул не пуст");
        let buy = pool_quote::swap(&ctx, &e, cash, true, U256::from(2_000_000u64)).unwrap();
        assert_eq!(buy.amount_out, U256::from(1_000_000u64), "{kind}: точка лесенки");
        let sell = pool_quote::swap(&ctx, &e, coin, true, U256::from(1_000_000u64)).unwrap();
        assert_eq!(sell.amount_out, U256::from(2_000_000u64), "{kind}: точка лесенки");
        let (buy, sell, _) = depth_band::band_units(&e, Decimal::from(5), &Err(String::new())).unwrap();
        assert!(!buy.is_zero() && !sell.is_zero(), "{kind}: глубина обеих сторон");
    }
}

#[test]
fn aqua_is_read_one_by_one() {
    assert!(load_batch::one_by_one(families::make("1inch-aqua", "aqua_swapvm").unwrap()));
}

#[test]
fn caller_algebra_with_a_ladder_is_not_empty() {
    let (coin, cash) = (Address::repeat_byte(0x11), Address::repeat_byte(0x22));
    for kind in ["algebra_integral_cypher", "algebra_integral_theorem"] {
        let mut e = route_common::base(kind, None, Address::repeat_byte(0x33), coin, cash);
        let bought = ladder([2_000_000, 20_000_000, 200_000_000], 1, 2);
        let sold = ladder([1_000_000, 10_000_000, 100_000_000], 2, 1);
        e.pool.state = load_metric::state((coin, cash), coin, coin, Some(0), bought, sold);
        assert!(!emptiness::empty(&e), "{kind}: лесенка есть");
        e.pool.state = load_metric::state((coin, cash), coin, coin, Some(0), vec![], vec![]);
        assert!(emptiness::empty(&e), "{kind}: лесенки нет");
    }
}

#[tokio::test]
async fn bridge_rate_takes_the_middle_pool() {
    let ctx = route_common::ctx().await;
    let (token, wrapped) = (Address::repeat_byte(0x11), Address::repeat_byte(0x22));
    let pool = |n: u8, tokens: u64, wraps: u64| {
        let mut e = route_common::base("pancakeswap_v2", Some(2500), Address::repeat_byte(n), token, wrapped);
        e.pool.state = PoolState::V2 { reserve0: U256::from(tokens), reserve1: U256::from(wraps) };
        e
    };
    let x = U256::from(1_000u64);
    // Два обычных пула 1 к 1 и один, где токен «стоит» в 200 000 раз дешевле.
    let pools = [
        pool(1, 1_000_000_000, 1_000_000_000),
        pool(2, 990_000_000, 1_000_000_000),
        pool(3, 1_000_000_000_000, 5_000_000),
    ];
    let best = rate::best_in(&ctx, &pools, token, wrapped, x).unwrap();
    let middle = rate::middle_in(&ctx, &pools, token, wrapped, x).unwrap();
    assert!(best > U256::from(100_000_000u64), "самый щедрый пул — испорченный: {best}");
    assert!(middle > U256::from(950u64) && middle < U256::from(1_010u64), "{middle}");
    // Из двух — меньшая; пулов нет — отказ.
    let two = rate::middle_in(&ctx, &pools[1..], token, wrapped, x).unwrap();
    assert!(two < U256::from(1_010u64), "{two}");
    assert!(rate::middle_in(&ctx, &pools[..0], token, wrapped, x).is_err());
}

#[tokio::test]
async fn history_block_opens_only_its_own_dex() {
    let ctx = route_common::ctx().await;
    let wait = std::time::Duration::from_millis(200);
    let id = "ekubo-v3-ethereum@ethereum";
    assert!(tokio::time::timeout(wait, history_gate::allowed(&ctx, id, "т")).await.is_err(), "не задана — пауза");
    let scope = Scope::Dex(id.into());
    ctx.settings.set(history_gate::FROM, scope, Some(json!(24133392)), "тест").await.unwrap();
    assert_eq!(history_gate::from_block(&ctx, id), Some(24133392));
    assert!(tokio::time::timeout(wait, history_gate::allowed(&ctx, id, "т")).await.unwrap());
    let other = "uniswap-v4-ethereum@ethereum";
    assert_eq!(history_gate::from_block(&ctx, other), None);
    assert!(tokio::time::timeout(wait, history_gate::allowed(&ctx, other, "т")).await.is_err(), "чужая DEX — пауза");
}
