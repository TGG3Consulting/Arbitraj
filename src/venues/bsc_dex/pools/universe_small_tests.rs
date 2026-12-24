//! Файл: venues/bsc_dex/pools/universe_small_tests.rs
//! Что делает: решение 620 (К27) — предотбор вселенной на записанных балансах пулов Umbrae DLMM / DAMM (Base,
//! tests/data/first_run_dex_2026-11-26/umbrae_base_directory.json); курс WETH — из резервов записанной пары Uniswap V2
//! WETH-USDC (tests/data/v2_pair_reason_620/base.json):
//! 1. dex.shallow_pools_per_pair не задана — мелкие спят, как раньше;
//! 2. предел 1 — у пары без глубокого пула подключается один самый денежный; у пары с глубоким — ни одного; меньше суммы
//!    пробы — спит; второй кусок с той же парой — спит;
//! 3. предел 2 — два на пару;
//! 4. у cbBTC нет другого пула — её мелкие пулы спят при любом пределе; пул USDC-cbBTC записи слушается (реестр) или допущен в этом
//!    куске — подключаются.
//!
//! Кто вызывает: cargo test. От чего зависит: hashflow/recovery_tests.rs (окружение). Моков нет.

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::super::super::hashflow::recovery_tests::{directory, parts};
use super::super::super::num::to_decimal;
use super::super::super::parts::Parts;
use super::super::universe_screen::judge;
use super::super::universe_store::{SRC_ENUM, UniPool};
use super::super::registry::Entry;
use super::*;
use crate::core::types::{Pool, PoolRef, PoolState};
use crate::settings::scope::Scope;

pub(super) const WETH: &str = "0x4200000000000000000000000000000000000006";
pub(super) const USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
const CBBTC: &str = "0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf";

pub(super) fn addr(v: &str) -> Address {
    v.parse().unwrap()
}

/// Пул и его балансы в целых токенах (decimals прочих монет записи — 18).
fn pool(family: &str, at: &str, tokens: [&str; 2], raw: [U256; 2]) -> (UniPool, Option<(Decimal, Decimal)>) {
    let dec = |t: &str| match t {
        USDC => 6,
        CBBTC => 8,
        _ => 18,
    };
    let [a, b] = [0, 1].map(|i| to_decimal(raw[i], dec(tokens[i])).unwrap());
    let p = UniPool {
        family: family.into(),
        address: addr(at),
        token0: addr(tokens[0]),
        token1: addr(tokens[1]),
        source: SRC_ENUM.into(),
        block: 1,
        live: true,
        id: None,
        multi: false,
        cand: None,
    };
    (p, Some((a, b)))
}

/// Пулы записи Umbrae.
pub(super) fn umbrae() -> Vec<(UniPool, Option<(Decimal, Decimal)>)> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/first_run_dex_2026-11-26/umbrae_base_directory.json");
    let d: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let num = |v: &Value| U256::from_str_radix(v.as_str().unwrap(), 10).unwrap();
    let mut out = Vec::new();
    for kind in ["dlmm", "damm"] {
        for m in d["markets"][kind].as_array().unwrap() {
            let t = [0, 1].map(|i| m["tokens"][i].as_str().unwrap());
            let b = [0, 1].map(|i| num(&m["balances"][i]));
            out.push(pool(kind, m["pool"].as_str().unwrap(), t, b));
        }
    }
    out
}

/// Курсы: якорь USDC и WETH из резервов пары Uniswap V2.
fn prices() -> Prices {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/v2_pair_reason_620/base.json");
    let d: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let raw = d["cases"][0]["answers"][0][0]["returnData"].as_str().unwrap();
    let word = |i: usize| U256::from_str_radix(&raw[2 + 64 * i..2 + 64 * (i + 1)], 16).unwrap();
    let p = Prices::default();
    p.anchor(addr(USDC));
    let v = judge(&p, vec![pool("uni", d["pair"].as_str().unwrap(), [WETH, USDC], [word(0), word(1)])], Decimal::TEN);
    assert_eq!(v.on.len(), 1, "глубокая пара даёт курс WETH");
    p
}

/// Окружение с пределом мелких пулов на пару и суммой пробы 5; реестр вселенной — пустой.
async fn env(limit: Option<u64>) -> (Parts, Registry) {
    let p = parts(&directory("small", 8453), 8453, Address::ZERO).await;
    let own = Scope::Venue(p.ctx.place.id.into());
    p.ctx.settings.set("check.probe_usdt", own.clone(), Some(json!("5")), "тест").await.unwrap();
    if let Some(n) = limit {
        p.ctx.settings.set(shallow_pick::NAME, own, Some(json!(n)), "тест").await.unwrap();
    }
    let reg = Registry::universe(p.ctx.place.id, None);
    (p, reg)
}

/// Другой пул cbBTC записи — USDC-cbBTC.
const OTHER: &str = "0x892d7d";

/// Он же в реестре: слушается.
fn listen(p: &Parts, reg: &Registry) {
    let all = umbrae();
    let x = &all.iter().find(|x| format!("{:#x}", x.0.address).starts_with(OTHER)).expect("пул записи").0;
    let family = super::super::families::make("uni", "v2_fork").unwrap();
    let zero = U256::ZERO;
    reg.put(Entry {
        family,
        pool: Pool {
            venue: p.ctx.venue(),
            family: family.id.into(),
            kind: family.kind,
            reference: PoolRef::Contract(x.address),
            token0: x.token0,
            token1: x.token1,
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            hooks: None,
            state: PoolState::V2 { reserve0: zero, reserve1: zero },
            block: 1,
            received_at: chrono::Utc::now(),
        },
        ticker: "cbBTC".into(),
        coin: addr(CBBTC),
        usdt: addr(USDC),
        key: None,
        ticks: None,
        bins: None,
        synced_block: 1,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    });
}

/// Предотбор записи при пороге `min`. Возвращает: подключаемые (адрес, пара), сколько спит.
fn screen(p: &Parts, reg: &Registry, prices: &Prices, min: i64) -> (Vec<(Address, Pair)>, usize) {
    screened(p, reg, prices, min, false)
}

/// То же; `admitted` — пул USDC-cbBTC уже допущен в этом куске.
fn screened(p: &Parts, reg: &Registry, prices: &Prices, min: i64, admitted: bool) -> (Vec<(Address, Pair)>, usize) {
    let mut v = judge(prices, umbrae(), Decimal::from(min));
    if admitted {
        let i = v.weak.iter().position(|x| format!("{:#x}", x.0.address).starts_with(OTHER)).expect("мелкий");
        let x = v.weak.remove(i);
        v.on.push(x);
    }
    admit(&p.ctx, reg, prices, &mut v);
    assert!(v.weak.is_empty() && v.asleep == v.sleepers.len());
    (v.on.iter().map(|(x, _)| (x.address, sorted(x.token0, x.token1))).collect(), v.asleep)
}

#[tokio::test]
async fn one_small_pool_per_pair_without_a_deep_one() {
    let btc = sorted(addr(WETH), addr(CBBTC));
    let usd = sorted(addr(WETH), addr(USDC));
    let of = |l: &[(Address, Pair)], p: Pair| l.iter().filter(|x| x.1 == p).count();
    // Порог 100: пары WETH-cbBTC (6–7 USD на стороне WETH) — мелкие; у WETH-USDC есть пул глубже порога.
    let (off, reg) = env(None).await;
    let (off, slept) = screen(&off, &reg, &prices(), 100);
    assert_eq!(of(&off, btc), 0, "предел не задан — мелкие спят");
    assert!(of(&off, usd) >= 1);
    let ((p, reg), known) = (env(Some(1)).await, prices());
    listen(&p, &reg);
    let (on, sleeping) = screen(&p, &reg, &known, 100);
    assert_eq!((of(&on, btc), of(&on, usd)), (1, of(&off, usd)), "{on:?}");
    let best = addr("0x4f8044a26619c0e71a346b682cab14e7b0247648");
    assert!(on.iter().any(|x| x.0 == best), "первым — самый денежный пул пары");
    assert!(sleeping < slept);
    // Второй кусок тем же процессом: место пары занято.
    assert_eq!(of(&screen(&p, &reg, &known, 100).0, btc), 0);
    let (two, reg) = env(Some(2)).await;
    listen(&two, &reg);
    let (two, _) = screen(&two, &reg, &prices(), 100);
    assert_eq!(of(&two, btc), 2);
    // Меньше суммы пробы на обеих сторонах — спит при любом пределе (0x4483…: 0,00015 WETH).
    let dust = addr("0x448388bf7a889977595de5177d874a1547dfe0df");
    let (many, reg) = env(Some(100)).await;
    let (many, _) = screen(&many, &reg, &prices(), 100);
    assert!(!many.iter().any(|x| x.0 == dust));
}

#[tokio::test]
async fn a_coin_without_another_pool_gives_no_cycle() {
    let btc = sorted(addr(WETH), addr(CBBTC));
    let count = |l: &[(Address, Pair)]| l.iter().filter(|x| x.1 == btc).count();
    let (p, reg) = env(Some(1)).await;
    // Единственный пул монеты круга не замыкает — спит, хотя место у пары есть.
    assert_eq!(count(&screened(&p, &reg, &prices(), 100, false).0), 0);
    // Другой пул монеты допущен в этом же куске — берётся.
    assert_eq!(count(&screened(&p, &reg, &prices(), 100, true).0), 1);
}
