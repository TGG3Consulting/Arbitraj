//! Файл: tests/hook_favour_592.rs
//! Что делает: решение 592 — правило «в нашу сторону» (check/quoter_favour.rs deny, second_input, confirms) у пулов с
//! крючком, на записях узла:
//! - hook_pools_2026-11-16: BASED (группа B/C) — расчёт блока N против квотера N+1 (±0,103 %): «квотер выше» проходит только
//!   при измеренной лесенке стороны, «ниже» — нет; CAKE 0xc6104625 (надбавка ≈ 0,30 %) — вторая сумма знак не
//!   подтверждает;
//! - two_swaps_2026-12-23: пул V4 без крючка (нулевой адрес) — запрета «крючок» нет, налоги действуют как прежде;
//! - hook_discount_2026-12-23 (R-A, README там же): 79 пулов с ненулевым крючком; группа A — один (VC / FLOCK): квотер =
//!   расчёт до единицы на 6 обменах, правило ему закрыто; квотер выше расчёта — у 4 пулов одного крючка, в допуске.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/hook_pools_common, tests/native_common. Моков нет.

mod hook_pools_common;
mod native_common;

use std::sync::Arc;

use alloy_primitives::aliases::I24;
use alloy_primitives::{Address, U256, U512};
use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::{HookGroup, HookImpact, HookStep, Side};
use arb::venues::bsc_dex::check::quoter_favour::{confirms, deny, second_input};
use arb::venues::bsc_dex::check::{hooks_probe::impact, reprobe_rule::side_steps, state::PoolTaxes};
use arb::venues::bsc_dex::check::quoter_compare::{Cmp, Nums};
use arb::venues::bsc_dex::pools::key::{InfinityPoolKeyData, PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::{hooks::info, registry::Entry};
use arb::venues::bsc_dex::quote::{pool_quote::swap_fee, quoter::diff_pct};
use hook_pools_common::{Pool, Rec, State, load, one_step, short, usdt};

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn zero_tax() -> PoolTaxes {
    PoolTaxes { one_share_only: false, buy_pct: d("0"), sell_pct: Some(d("0")), transfer_pct: d("0") }
}

fn entry(kind: &str, key: &PoolKey) -> Entry {
    let mut e = native_common::entry(kind, None);
    e.pool.hooks = Some(info(key));
    e
}

fn infinity(p: &Pool) -> PoolKey {
    let (currency0, currency1, hooks) = (p.currency0, p.currency1, p.hooks);
    PoolKey::Infinity(InfinityPoolKeyData { currency0, currency1, hooks, manager: p.manager, fee: p.fee, parameters: p.parameters })
}

fn pool<'a>(rec: &'a Rec, id: &str) -> (&'a String, &'a Pool) {
    rec.pools.iter().find(|(k, _)| short(k) == id).unwrap()
}

/// Пауза сверки: наш расчёт по состоянию `s` против ответа квотера.
fn pause(s: &State, z: bool, amount: U256, remote: U256) -> Cmp {
    let local = one_step(s, z, amount, swap_fee(s.protocol_fee, s.lp_fee, z)).0;
    let (pct, limit) = (diff_pct(local, remote).unwrap(), d("0.1"));
    Cmp::Pause { block: 0, why: String::new(), nums: Some(Nums { local, remote, pct, limit }) }
}

/// Записанные вызовы квотера стороны на блоке, по возрастанию входа: (направление, вход, выход).
fn calls(rec: &Rec, id: &str, block: u64, token_in: Address) -> Vec<(bool, U256, U256)> {
    let p = &rec.pools[id];
    let mut out: Vec<_> = rec.quotes.iter().filter(|q| q.pool == id && q.block == block && q.from.is_none())
        .filter(|q| token_in == if q.zero_for_one { p.currency0 } else { p.currency1 })
        .map(|q| (q.zero_for_one, q.amount, q.out.clone().unwrap())).collect();
    out.sort_by_key(|c| c.1);
    out
}

/// Лесенка стороны по записанным вызовам: влияние — формулой пробы крючка (check/hooks_probe.rs impact).
fn ladder(s: &State, side: Side, calls: &[(bool, U256, U256)]) -> HookImpact {
    let steps: Vec<HookStep> = calls.iter().map(|(z, amount, out)| {
        let ours = one_step(s, *z, *amount, swap_fee(s.protocol_fee, s.lp_fee, *z)).0;
        HookStep { amount_in: *amount, usd: Decimal::ONE, pct: impact(ours, *out).unwrap(), coins: None, quoter_out: None }
    }).collect();
    let steps = Arc::new(steps);
    let (buy, sell) = if side == Side::Buy { (steps, Arc::default()) } else { (Arc::default(), steps) };
    HookImpact { buy, sell, ..Default::default() }
}

fn step(i: &HookImpact, side: Side, first: U256) -> Option<U256> {
    second_input(first, &side_steps(i, side).iter().map(|s| s.amount_in).collect::<Vec<_>>())
}

#[test]
fn discount_passes_only_with_the_measured_ladder_of_the_side() {
    let rec = load();
    let (id, p) = pool(&rec, "0xe85bc115");
    let blocks: Vec<u64> = p.at.keys().copied().collect();
    let (old, usdt) = (&p.at[&blocks[0]], usdt(&rec));
    let coin = if p.currency0 == usdt { p.currency1 } else { p.currency0 };
    let e = entry("pancakeswap_infinity_cl", &infinity(p));
    assert_ne!(e.pool.hooks.as_ref().unwrap().group, HookGroup::A);
    let tax = zero_tax();
    // Покупка: квотер выше расчёта; продажа: ниже.
    for (side, token_in, above) in [(Side::Buy, usdt, true), (Side::Sell, coin, false)] {
        let all = calls(&rec, id, blocks[1], token_in);
        let (small, top) = (all[0], *all.last().unwrap());
        let measured = ladder(old, side, &all);
        let second = step(&measured, side, top.1);
        assert_eq!(second, Some(small.1), "ступень не больше половины верхней");
        assert_eq!(deny(&e, Some(&tax), side, d("0.1"), false, second), None);
        for c in [small, top] {
            assert_eq!(confirms(&pause(old, c.0, c.1, c.2), d("50")), above, "{side:?} {}", c.1);
        }
        // Выше потолка — не подтверждает.
        assert!(!confirms(&pause(old, small.0, small.1, small.2), d("0.05")));
        // Лесенки нет, она другой стороны или ступени ≤ ½ нет — прежняя пауза с причиной.
        let other = if side == Side::Buy { Side::Sell } else { Side::Buy };
        for none in [None, step(&measured, other, top.1), step(&measured, side, small.1)] {
            let why = deny(&e, Some(&tax), side, d("0.1"), false, none).unwrap();
            assert!(why.contains("нет измеренной лесенки стороны"), "{why}");
        }
        // Налоги и виртуальный квотер действуют и при лесенке.
        assert!(deny(&e, None, side, d("0.1"), false, second).unwrap().contains("не измерены"));
        assert!(deny(&e, Some(&tax), side, d("0.1"), true, second).unwrap().contains("виртуальный"));
    }
}

#[test]
fn surcharge_is_not_confirmed_by_the_second_amount() {
    let rec = load();
    let (id, p) = pool(&rec, "0xc6104625");
    let (block, s) = p.at.iter().next().unwrap();
    let all = [p.currency0, p.currency1].map(|t| calls(&rec, id, *block, t)).concat();
    assert_eq!(all.len(), 4);
    assert!(all.iter().all(|c| !confirms(&pause(s, c.0, c.1, c.2), d("50"))));
}

fn read(path: &str) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn uniswap(key: &Value) -> PoolKey {
    let a = |i: usize| key[i].as_str().unwrap().parse::<Address>().unwrap();
    let (fee, tick_spacing) = (key[2].as_u64().unwrap() as u32, I24::try_from(key[3].as_i64().unwrap()).unwrap());
    PoolKey::Uniswap(UniswapPoolKeyData { currency0: a(0), currency1: a(1), fee, tick_spacing, hooks: a(4) })
}

#[test]
fn zero_hook_address_is_a_plain_pool() {
    let book = read("tests/data/two_swaps_2026-12-23/bsc.json");
    let row = book["pools"].as_array().unwrap().iter().find(|p| p["kind"] == "v4").unwrap();
    let key = uniswap(&serde_json::json!([row["token_in"], row["token_out"], 100, 1, Address::ZERO]));
    let e = entry("uniswap_v4", &key);
    assert!(e.pool.hooks.as_ref().unwrap().address.is_zero());
    let tax = zero_tax();
    assert_eq!(deny(&e, Some(&tax), Side::Buy, d("0.1"), false, None), None);
    let no_sell = PoolTaxes { sell_pct: None, ..zero_tax() };
    assert!(deny(&e, Some(&no_sell), Side::Sell, d("0.1"), false, None).unwrap().contains("налог"));
}

#[test]
fn recorded_hooks_have_one_group_a_pool_and_no_discount_above_the_tolerance() {
    let (mut pools, mut plain, mut above) = (0, 0, Vec::new());
    for net in ["bsc", "base", "ethereum"] {
        for p in read(&format!("tests/data/hook_discount_2026-12-23/{net}.json"))["pools"].as_array().unwrap() {
            pools += 1;
            let num = |v: &Value| v.as_str().unwrap().parse::<U512>().unwrap();
            let (price, liq) = (num(&p["price"]), num(&p["liquidity"]));
            let mut top = Decimal::ZERO;
            for c in p["cases"].as_array().unwrap().iter().filter(|c| c["quoter"].is_string()) {
                // Расчёт записи — SwapMath внутри диапазона — повторяется здесь.
                let net = num(&c["amount"]) * U512::from(1_000_000 - c["fee"].as_u64().unwrap()) / U512::from(1_000_000u32);
                let side = liq << 96usize;
                let ours = if c["zero_for_one"].as_bool().unwrap() {
                    (liq * (price - (side * price).div_ceil(side + net * price))) >> 96usize
                } else {
                    let next = price + (net << 96usize) / liq;
                    side * (next - price) / next / price
                };
                assert_eq!(ours, num(&c["ours"]));
                let (a, b): (Decimal, Decimal) = (ours.to_string().parse().unwrap(), c["quoter"].as_str().unwrap().parse().unwrap());
                if !a.is_zero() {
                    top = top.max((b - a) / a * Decimal::ONE_HUNDRED);
                }
            }
            if top > Decimal::ZERO {
                above.push((p["hooks"].as_str().unwrap().to_string(), top));
            }
            if p["group"] == "A" {
                let key = uniswap(&p["key"]);
                assert_eq!(key.id().to_string(), p["id"].as_str().unwrap());
                let e = entry("uniswap_v4", &key);
                assert_eq!(e.pool.hooks.as_ref().unwrap().group, HookGroup::A);
                let half = Some(U256::from(1u8));
                assert!(deny(&e, Some(&zero_tax()), Side::Buy, d("0.1"), false, half).unwrap().contains("группы A"));
                let cases = p["cases"].as_array().unwrap();
                assert!(cases.len() == 6 && cases.iter().all(|c| c["ours"] == c["quoter"]));
                plain += 1;
            }
        }
    }
    assert_eq!((pools, plain, above.len()), (79, 1, 4));
    assert!(above.iter().all(|(h, pct)| h == "0x81f989dcb1677ccea3a4f822aa871c08bd2400c4" && *pct < d("0.01")), "{above:?}");
}
