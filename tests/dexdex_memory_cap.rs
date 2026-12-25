//! Файл: tests/dexdex_memory_cap.rs
//! Что делает: суд С-8-5 — предел кругов прохода вселенной (quote/cycle_wait.rs Memory::due, BaseSet) на НАСТОЯЩИХ
//! записях шести пулов BSC (tests/data/routes_2026-10-29 и routes_2026-10-30; route_common), круги — полным перебором
//! вселенной (quote/cycle_enum.rs) по графу записи, курс и глубина — как их видит перебор:
//! (1) «не беднее» при пределе: по каждой базе (USDT, WBNB, CAKE) k-й лучший круг к расчёту у вселенной не хуже k-го
//!     лучшего круга прежнего пути (quote/cycle_rank.rs top, те же max_cycles; ρ < 1 прежний путь не считает —
//!     решение 373), при max_cycles = 1 и 2;
//! (2) П2-5: два прохода — круг A (лучший у USDT) стал хуже B (пул A, которого нет у B, изменился; пулы B не
//!     менялись — перебор B заново не находит): с памятью dex_dex.max_cycles_memory B считается во втором проходе;
//!     при памяти = max_cycles (как было до суда) B потерян — тест различает;
//! (3) П2-6: режим займа — max_cycles на каждую базу base_tokens и один общий max_cycles на все прочие базы займа;
//! (4) dex_dex.max_cycles_memory без молчаливого значения: не задана или меньше max_cycles — NotConfigured.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, pools::graph, quote::{cycle_enum, cycle_rank,
//! cycle_rate, cycle_bound, cycle_wait}}.

mod route_common;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::pools::graph::{self, Graph};
use arb::venues::bsc_dex::quote::cycle_enum::{self, Found, Limits};
use arb::venues::bsc_dex::quote::cycle_wait::{self, BaseSet, Events, Memory};
use arb::venues::bsc_dex::quote::{cycle_bound, cycle_pick, cycle_rank, cycle_rate};
use route_common::*;

const DIRS: [&str; 2] = ["tests/data/routes_2026-10-29", "tests/data/routes_2026-10-30"];

/// Граф записи и все круги полного перебора вселенной. Ошибок нет (паника — тест).
async fn circles(dir: &str) -> (arb::venues::bsc_dex::parts::Parts, Graph, Vec<Found>) {
    let p = parts_from(dir).await;
    let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).expect("граф записи");
    let all: Vec<usize> = (0..g.len()).collect();
    let mut rates = cycle_rate::Rates::new(&g, p.registry.depth());
    let mut bounds = cycle_bound::Bounds::new(&g);
    let lim = Limits { max_len: 4, branches: 100_000, deadline: Instant::now() + Duration::from_secs(60) };
    let (found, _, left) = cycle_enum::run(&p.ctx, &g, (&mut rates, &mut bounds), &all, &lim);
    assert!(left.is_empty() && !found.is_empty(), "{dir}: перебор не завершён или кругов нет");
    (p, g, found)
}

/// Шаги круга (пул, токен входа). Ошибок нет.
fn steps(g: &Graph, f: &Found) -> Vec<(PoolRef, Address)> {
    f.hops.iter().map(|&(i, t)| (g.edge(i).entry.pool.reference.clone(), t)).collect()
}

/// Память со всеми кругами перебора. Ошибок нет.
fn memory(g: &Graph, found: &[Found]) -> Memory {
    let mut m = Memory::default();
    for f in found {
        m.found(f.key.clone(), steps(g, f), f.rate, f.deep);
    }
    m
}

/// Порядок кругов (глубокий, курс) — больше лучше. Ошибок нет.
fn better(a: (bool, f64), b: (bool, f64)) -> bool {
    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).is_ge()
}

/// Круги прежнего пути по базе (top max_cycles, ρ ≥ 1) — порядок (глубокий, курс) по перебору вселенной, лучшие первыми.
fn old_top(p: &arb::venues::bsc_dex::parts::Parts, g: &Graph, by: &HashMap<Vec<u8>, (bool, f64)>, base: Address, cap: usize) -> Vec<(bool, f64)> {
    let mut rates = cycle_rate::Rates::new(g, p.registry.depth());
    let mut out = Vec::new();
    for path in cycle_rank::top(&p.ctx, g, &mut rates, base, 4, cap, None).paths {
        let hops: Vec<(usize, Address)> = path
            .steps
            .iter()
            .map(|s| ((0..g.len()).find(|&i| g.edge(i).entry.pool.reference == s.edge.entry.pool.reference).unwrap(), s.token_in))
            .collect();
        let mut b = cycle_bound::Bounds::new(g);
        if hops.iter().fold(1.0, |acc, &(i, t)| cycle_bound::mul_up(acc, b.edge(&p.ctx, g, i, t))) >= 1.0 {
            out.push(*by.get(&cycle_enum::canon(g, &hops)).expect("круг прежнего пути не найден перебором вселенной"));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    out
}

/// Круги ключей `keys` с базой `t` — (глубокий, курс) в порядке ключей. Ошибок нет.
fn with_base(m: &Memory, keys: &[Vec<u8>], t: Address) -> Vec<(bool, f64)> {
    keys.iter().filter_map(|k| m.kept.get(k)).filter(|k| k.steps.iter().any(|s| s.1 == t)).map(|k| (k.deep, k.rate)).collect()
}

/// Решение 668: второй вариант тех же монет занимает место, только если годного набора монет без места не осталось.
fn one_of_each(m: &Memory, keys: &[Vec<u8>], t: Address) {
    let set = |k: &cycle_wait::Kept| {
        let mut v: Vec<Address> = k.steps.iter().map(|s| s.1).collect();
        v.sort();
        (k.deep, v)
    };
    let mine: Vec<_> = keys.iter().map(|k| set(&m.kept[k])).filter(|s| s.1.contains(&t)).collect();
    let twice = |deep: bool| mine.iter().any(|x| x.0 == deep && mine.iter().filter(|y| *y == x).count() > 1);
    for (key, k) in m.kept.iter().filter(|(_, k)| k.rate >= 1.0 && twice(k.deep)) {
        let (s, has) = (set(k), keys.contains(key));
        assert!(has || !s.1.contains(&t) || mine.contains(&s), "{t:#x}: набор монет без места при повторах у другого");
    }
}

#[tokio::test]
async fn kth_best_per_base_not_worse_than_old_path() {
    let listed: HashSet<Address> = [USDT, WBNB, CAKE].into_iter().collect();
    for dir in DIRS {
        let (p, g, found) = circles(dir).await;
        let by: HashMap<Vec<u8>, (bool, f64)> = found.iter().map(|f| (f.key.clone(), (f.deep, f.rate))).collect();
        for cap in [1usize, 2] {
            let mut m = memory(&g, &found);
            let keys = m.due(&Events::default(), (cap, 1000), &BaseSet { listed: listed.clone(), loan: false });
            let mut compared = 0;
            if cap > 1 {
                listed.iter().for_each(|t| one_of_each(&m, &keys, *t));
                continue;
            }
            for t in [USDT, WBNB, CAKE] {
                let (old, uni) = (old_top(&p, &g, &by, t, cap), with_base(&m, &keys, t));
                for (k, o) in old.iter().enumerate() {
                    let u = uni.get(k).copied();
                    assert!(u.is_some_and(|u| better(u, *o)), "{dir}, max_cycles {cap}, база {t:#x}: {k}-й круг вселенной {u:?} хуже прежнего {o:?}");
                    compared += 1;
                }
            }
            assert!(compared > 0, "{dir}: у прежнего пути нет кругов — сравнивать нечего");
        }
    }
}

/// Два прохода П2-5 с памятью `keep` кругов на базу (max_cycles = 1, база USDT). Возвращает: (B, ключи второго
/// прохода). Ошибок нет (паника — тест).
fn two_passes(g: &Graph, found: &[Found], keep: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
    let bs = BaseSet { listed: [USDT].into_iter().collect(), loan: false };
    let mut m = memory(g, found);
    let first = m.due(&Events::default(), (1, keep), &bs);
    let a = found.iter().find(|f| first.contains(&f.key)).expect("первый проход: круга USDT нет");
    let a_pools: HashSet<PoolRef> = steps(g, a).into_iter().map(|s| s.0).collect();
    // B — лучший из прочих кругов USDT, у которого есть пул вне A (его пулы не меняются); лучшие B прочие содержат
    // все пулы A — с изменённым уходят из памяти (перебор найдёт заново).
    let mut rest: Vec<&Found> = found.iter().filter(|f| f.key != a.key && f.hops.iter().any(|h| h.1 == USDT)).collect();
    rest.sort_by(|x, y| y.deep.cmp(&x.deep).then(y.rate.total_cmp(&x.rate)).then(x.key.cmp(&y.key)));
    let b = rest.into_iter().find(|f| !a_pools.is_subset(&steps(g, f).into_iter().map(|s| s.0).collect())).expect("нет круга B");
    let b_pools: HashSet<PoolRef> = steps(g, b).into_iter().map(|s| s.0).collect();
    let changed: HashSet<PoolRef> = a_pools.difference(&b_pools).cloned().collect();
    // A стал хуже B: курс — наименьший из записанных кругов, сторона не глубокая.
    let worst = found.iter().map(|f| f.rate).fold(f64::INFINITY, f64::min);
    assert!(better((b.deep, b.rate), (false, worst)) && (b.deep, b.rate) != (false, worst), "B не лучше ухудшенного A");
    m.drop_changed(&changed);
    m.found(a.key.clone(), steps(g, a), worst, false);
    (b.key.clone(), m.due(&Events::default(), (1, keep), &bs))
}

#[tokio::test]
async fn evicted_circle_is_counted_when_best_gets_worse() {
    for dir in DIRS {
        let (_, g, found) = circles(dir).await;
        let (b, second) = two_passes(&g, &found, 1000);
        assert!(second.contains(&b), "{dir}: вытесненный круг B потерян — во втором проходе не считается");
        let (b, second) = two_passes(&g, &found, 1);
        assert!(!second.contains(&b), "{dir}: память = max_cycles тоже держит B — тест не различает");
    }
}

#[tokio::test]
async fn loan_mode_cap_per_listed_base_plus_one_shared() {
    for dir in DIRS {
        let (_, g, found) = circles(dir).await;
        for cap in [1usize, 2] {
            let mut m = memory(&g, &found);
            let keys = m.due(&Events::default(), (cap, 1000), &BaseSet { listed: [USDT].into_iter().collect(), loan: true });
            assert!(keys.len() <= cap * 2, "{dir}: займ — к расчёту {} больше max_cycles·(1 + 1)", keys.len());
            let mut order: Vec<&Found> = found.iter().collect();
            let toks = |f: &&Found| f.hops.iter().map(|h| h.1).collect::<Vec<_>>();
            cycle_pick::sort(&mut order, |f| (0, f.deep, f.rate), toks, |x, y| x.key.cmp(&y.key));
            let usdt: Vec<&Found> = order.iter().copied().filter(|f| f.hops.iter().any(|h| h.1 == USDT)).take(cap).collect();
            let other: Vec<&Found> = order.iter().copied().filter(|f| f.hops.iter().any(|h| h.1 != USDT)).take(cap).collect();
            for f in usdt.iter().chain(&other) {
                assert!(keys.contains(&f.key), "{dir}, max_cycles {cap}: лучший круг базы не идёт к расчёту");
            }
            let mut m = memory(&g, &found);
            let wallet = m.due(&Events::default(), (cap, 1000), &BaseSet { listed: [USDT].into_iter().collect(), loan: false });
            assert!(wallet.len() <= cap && wallet.iter().all(|k| usdt.iter().any(|f| &f.key == k)), "{dir}: без займа — только база USDT");
        }
    }
}

#[tokio::test]
async fn memory_cap_has_no_silent_value() {
    let p = parts().await;
    assert!(cycle_wait::memory_cap(&p.ctx, 20).is_err(), "не задана — не NotConfigured");
    for (v, ok) in [(10, false), (20, true), (200, true)] {
        let s = Scope::Venue("bsc_dex".into());
        p.ctx.settings.set("dex_dex.max_cycles_memory", s, Some(json!(v)), "тест").await.unwrap();
        assert_eq!(cycle_wait::memory_cap(&p.ctx, 20).ok(), ok.then_some(v as usize), "память {v} при max_cycles 20");
    }
}
