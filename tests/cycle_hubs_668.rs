//! Файл: tests/cycle_hubs_668.rs
//! Что проверяет: решение 668, часть 2:
//! - шесть хабов по 30 пулов на пару, у 30 % пулов нет строгого верха: память и время поиска в пределе, у набора монет — не
//!   больше заданного числа вариантов, ни один набор не потерян, отрезанное посчитано, срок действует и на находки;
//! - повороты и режимы круга на записанных пулах (tests/cycle_common) делят найденный вход: прибыль та же до 0,1 %.
//!
//! Условное: граф хабов — модель по заданию (записи с таким числом пулов нет): пара записи universe_rate_640 с другими
//! монетами, резервами и адресом; пул без строгого верха — с крючком (bound_rate.rs).
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_rate_common, cycle_common, size_common}.

mod cycle_common;
mod route_common;
mod size_common;
mod universe_rate_common;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{HookGroup, HookInfo, PoolRef, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::graph::Graph;
use arb::venues::bsc_dex::pools::{graph_full, universe_sides};
use arb::venues::bsc_dex::quote::cycle_bound::Bounds;
use arb::venues::bsc_dex::quote::cycle_opt;
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::cycle_short::{self, Bar, Short};
use arb::venues::bsc_dex::quote::cycle_short_table::Table;
use arb::venues::bsc_dex::quote::path::Path;
use universe_rate_common::{Scene, USDT, pairs, place};

const HUBS: u64 = 6;
const POOLS: u64 = 30;

fn address(n: u64) -> Address {
    Address::from_word(U256::from(n).into())
}

/// Модель хабов (см. шапку): все монеты по доллару, цены пулов врозь до 0,4 %.
async fn hubs() -> Scene {
    let s = place(false).await;
    let sample = pairs(&s.c).remove(0);
    let coins: Vec<Address> = (0..HUBS).map(|i| if i == 0 { USDT } else { address(0xC0_0000 + i) }).collect();
    for t in [&s.u.tokens, &s.p.tokens] {
        coins.iter().for_each(|c| t.remember_decimals(*c, 6));
    }
    let mut n = 0;
    for (i, x) in coins.iter().enumerate() {
        for y in &coins[i + 1..] {
            for _ in 0..POOLS {
                let mut e = sample.clone();
                let (t0, t1) = (*x.min(y), *x.max(y));
                let (coin, counter) = universe_sides::of(&s.c, sample.family, (t0, t1));
                (e.pool.token0, e.pool.token1, e.coin, e.usdt) = (t0, t1, coin, counter);
                e.pool.reference = PoolRef::Contract(address(0xF00_0000 + n));
                let deep = U256::from(1_000_000_000_000u64 + n * 1_000_000);
                e.pool.state =
                    PoolState::V2 { reserve0: deep, reserve1: deep * U256::from(9_980 + n * 7 % 41) / U256::from(10_000) };
                if n % 10 < 3 {
                    let address = address(0xAAAA);
                    e.pool.hooks = Some(HookInfo {
                        address,
                        group: HookGroup::B,
                        dynamic_fee: false,
                        before_swap: true,
                        after_swap: false,
                        before_swap_returns_delta: false,
                        after_swap_returns_delta: false,
                        raw_bits: 0x80,
                    });
                }
                s.u.reg.put(e);
                n += 1;
            }
        }
    }
    s
}

fn sets(g: &Graph, v: &[Short]) -> HashSet<Vec<Address>> {
    let one = |s: &Short| {
        let mut c: Vec<Address> = s.steps(g).iter().map(|x| x.1).collect();
        c.sort();
        c
    };
    v.iter().map(one).collect()
}

#[tokio::test]
async fn hubs_without_strict_top_stay_within_time_and_memory() {
    let s = hubs().await;
    // Первый отбор — сразу на все пулы пары: повторный трогает только изменённые пары.
    let (mut w, _) = graph_full::build(&s.c, &s.u.reg, &s.u.tokens.anchored_now(&s.c), s.basis(), &|| true).unwrap();
    let (g, _) = w.publish(POOLS as usize);
    let pools = HUBS * (HUBS - 1) / 2 * POOLS;
    assert_eq!(g.len() as u64, pools, "модель не вся в графе");
    let mut b = Bounds::new(&g);
    let t = Table::new(&s.c, &g, &mut b);
    let open = (0..g.len()).filter(|&i| b.edge(&s.c, &g, i, g.edge(i).a).is_infinite()).count();
    assert_eq!(open as u64, pools * 3 / 10, "пулов без строгого верха");
    let all: Vec<usize> = (0..g.len()).collect();
    let run = |keep: usize, ms: u64| {
        let (mut r, t0) = (Rates::new(&g, s.u.reg.depth()), Instant::now());
        let got = cycle_short::run((&s.c, &g), &t, &mut r, &all, &Bar { len: 3, keep, end: t0 + Duration::from_millis(ms) });
        (got, t0.elapsed())
    };
    let hour = 3_600_000;
    let ((full, st, left), took) = run(usize::MAX, hour);
    assert!(left.is_empty() && st.spare == 0 && full.len() > 100_000, "модель слабее задания: {st:?}");
    let ((few, cut, left), quick) = run(100, hour);
    let size = |v: &[Short]| std::mem::size_of_val(v) / 1024;
    println!(
        "без предела: {} кругов, {} КБ, {took:?}; по 100 на набор: {}, {} КБ, {quick:?}",
        full.len(),
        size(&full),
        few.len(),
        size(&few)
    );
    assert!(left.is_empty() && cut.found == st.found && few.len() as u64 + cut.spare == cut.found, "отрезанное не посчитано");
    assert_eq!(sets(&g, &few), sets(&g, &full), "набор монет потерян");
    // У набора места раздельны только по глубине и ярусу сторон (годная, ждущая, плохая).
    assert!(few.len() <= sets(&g, &full).len() * 100 * 6 && size(&few) < 2_048);
    // Срок: находок много, а проход выходит вовремя (запас — на отладочную сборку) и помнит, что не прошёл.
    let ((_, _, left), took) = run(100, 5);
    assert!(!left.is_empty() && took < Duration::from_secs(2), "срок 5 мс: {took:?}, осталось рёбер {}", left.len());
}

#[tokio::test]
async fn turns_of_a_circle_share_the_input() {
    let s = cycle_common::Scene::load().await;
    s.ctx().settings.set("size.refine_steps", Scope::Global, Some(json!(30)), "тест").await.unwrap();
    let gain = |p: &Path| p.usdt - p.coins;
    let (mut slow, mut fast, mut seen) = (Duration::ZERO, Duration::ZERO, 0);
    for (name, legs) in s.cycles(1).into_iter().chain(s.cycles(100)) {
        let turns: Vec<Vec<_>> = (0..legs.len()).map(|k| legs[k..].iter().chain(&legs[..k]).cloned().collect()).collect();
        for cap in [Decimal::from(1_000), Decimal::from(1_000_000)] {
            let t0 = Instant::now();
            // Каждый поворот — дважды: с кошелька и в займ.
            let full: Vec<_> = turns.iter().flat_map(|l| [l, l]).map(|l| cycle_opt::best(s.ctx(), l, cap).ok()).collect();
            slow += t0.elapsed();
            let t0 = Instant::now();
            let work =
                async { turns.iter().flat_map(|l| [l, l]).map(|l| cycle_opt::shared(s.ctx(), l, cap).ok()).collect::<Vec<_>>() };
            let short = cycle_opt::circle(work).await;
            fast += t0.elapsed();
            for (a, b) in full.iter().zip(&short) {
                let (Some(a), Some(b)) = (a, b) else {
                    assert_eq!(a.is_some(), b.is_some(), "{name}, потолок {cap}: вход не найден");
                    continue;
                };
                seen += usize::from(gain(a) > Decimal::ZERO);
                let lost = gain(a) - gain(b);
                assert!(lost <= gain(a).abs() / Decimal::from(1_000), "{name}, потолок {cap}: {} вместо {}", gain(b), gain(a));
            }
        }
    }
    println!("прибыльных поворотов {seen}; каждый с нуля {slow:?}, с общим входом {fast:?}");
    assert!(seen > 0, "прибыльных кругов на записи нет — проверять нечего");
}
