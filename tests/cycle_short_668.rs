//! Файл: tests/cycle_short_668.rs
//! Что проверяет: решение 668 — прямой поиск кругов в два-три пула на записях: пулы CAKE 29.10 и 30.10 (BSC) и 6291 пара
//! Uniswap V2 Ethereum 24.12 (ядро записи — пары, у обеих монет которых есть вторая пара; с копиями пулов — условными). Число
//! кругов на каждой сцене — точное: посчитано отдельно, целыми числами по резервам записи. Прежний перебор без срока и предела ветвей не находит ничего сверх нового; круг через
//! несколько изменённых пулов — один раз; через часть пулов — ровно их круги; числа рёбер из памяти дают те же круги;
//! очередь: дольше ждущий — первым, хаб — последним; места базы — сначала разным монетам.
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_rate_common}.

mod route_common;
mod universe_rate_common;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use arb::core::types::PoolRef;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::pools::graph::{self, Edge, Graph};
use arb::venues::bsc_dex::pools::graph_why;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::quote::cycle_bound::Bounds;
use arb::venues::bsc_dex::quote::cycle_cells::Cells;
use arb::venues::bsc_dex::quote::cycle_enum::{self, Limits, canon};
use arb::venues::bsc_dex::quote::cycle_pick::{self, BaseSet};
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::cycle_short::{self, Bar};
use arb::venues::bsc_dex::quote::cycle_short_table::Table;
use arb::venues::bsc_dex::quote::cycle_uni_find::queue;
use universe_rate_common::{PER_EDGE, WETH_USDT, copy, pairs, place, scene};

type Keys = HashSet<Vec<u8>>;

/// Срока нет: эталон полон при любой скорости машины.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(1_000_000_000)
}

fn bar(end: Instant) -> Bar {
    Bar { len: 3, keep: usize::MAX, end }
}

/// Новый поиск через `starts`: ключи кругов; повторов нет.
fn new(ctx: &Ctx, g: &Graph, (r, b): (&mut Rates, &mut Bounds), starts: &[usize]) -> Keys {
    let t = Table::new(ctx, g, b);
    let (found, st, left) = cycle_short::run((ctx, g), &t, r, starts, &bar(later()));
    assert!(left.is_empty() && st.found == found.len() as u64 && st.spare == 0);
    let keys: Keys = found.iter().map(|s| canon(g, &s.steps(g))).collect();
    assert_eq!(keys.len(), found.len(), "круг выдан дважды");
    keys
}

/// Сверка с прежним перебором на графе: все пулы, часть пулов (малая запись — каждый пул отдельно, иначе каждый седьмой),
/// затем числа рёбер из памяти. Через часть пулов кругов может не быть — тогда их нет у обоих. `want` — сколько кругов на сцене.
fn same(name: &str, ctx: &Ctx, g: &Graph, reg: &Registry, want: usize) {
    let fresh = || (Rates::new(g, reg.depth()), Bounds::new(g));
    let all: Vec<usize> = (0..g.len()).collect();
    let some: Vec<Vec<usize>> = match g.len() {
        n if n < 100 => all.iter().map(|&i| vec![i]).collect(),
        _ => vec![all.iter().copied().step_by(7).collect()],
    };
    for starts in std::iter::once(&all).chain(&some) {
        let (mut r, mut b) = fresh();
        let lim = Limits { max_len: 3, branches: u64::MAX, deadline: later() };
        let (old, st, left) = cycle_enum::run(ctx, g, (&mut r, &mut b), starts, &lim);
        assert!(left.is_empty() && !st.timed_out && st.cut == 0, "{name}: прежний перебор не полный: {st:?}");
        assert!(starts.len() < all.len() || old.len() == want, "{name}: на сцене кругов {} вместо {want}", old.len());
        let old: Keys = old.into_iter().map(|f| f.key).collect();
        let (mut r, mut b) = fresh();
        let t0 = Instant::now();
        let got = new(ctx, g, (&mut r, &mut b), starts);
        println!("{name}: рёбер {}, изменено {}, кругов {}, {:?}", g.len(), starts.len(), got.len(), t0.elapsed());
        assert_eq!(old.difference(&got).count(), 0, "{name}: круг прежнего перебора потерян");
        assert_eq!(got.difference(&old).count(), 0, "{name}: лишний круг");
        let mut cells = Cells::default();
        cells.save(g, 5, &r, &b);
        let (mut r, mut b) = fresh();
        assert_eq!(cells.load(g, 6, &mut r, &mut b), 0, "{name}: настройки сменились");
        let known = (0..g.len()).filter(|&i| g.edge(i).entry.state_gen != 0).count();
        assert_eq!(cells.load(g, 5, &mut r, &mut b), known, "{name}");
        assert_eq!(new(ctx, g, (&mut r, &mut b), starts), got, "{name}: из памяти — другие круги");
    }
}

#[tokio::test]
async fn nothing_the_old_search_finds_is_lost() {
    for dir in ["tests/data/routes_2026-10-29", "tests/data/routes_2026-10-30"] {
        let p = route_common::parts_from(dir).await;
        let g = graph::build(&p.ctx, &p.registry, &p.tokens, 18).unwrap();
        same(dir, &p.ctx, &g, &p.registry, 1);
    }
}

/// Пары, через которые может идти круг: у обеих монет есть другая пара. Порядок — прежний.
fn core(mut list: Vec<Entry>) -> Vec<Entry> {
    loop {
        let mut met: HashMap<Address, usize> = HashMap::new();
        list.iter().flat_map(|e| [e.pool.token0, e.pool.token1]).for_each(|t| *met.entry(t).or_default() += 1);
        let was = list.len();
        list.retain(|e| met[&e.pool.token0] > 1 && met[&e.pool.token1] > 1);
        if list.len() == was {
            return list;
        }
    }
}

/// Граф всех пулов реестра, без отсева по глубине: проверяется поиск, а не допуск.
fn whole(reg: &Registry) -> Graph {
    let edge = |e: &Arc<Entry>| Arc::new(Edge { entry: (**e).clone(), a: e.coin, b: e.usdt });
    Graph::from_edges(reg.snapshot().iter().map(edge).collect())
}

/// Запись Ethereum: 1469 кругов в три пула; с копией каждой 13-й пары (вдвое глубже, цена выше на 2 % и больше) — круги в два пула
/// и варианты одного набора монет.
#[tokio::test]
async fn nothing_is_lost_on_the_ethereum_record() {
    let s = place(false).await;
    let list = core(pairs(&s.c));
    assert_eq!(list.len(), 1339, "ядро записи другое");
    list.iter().for_each(|e| s.u.reg.put(e.clone()));
    same("Ethereum", &s.c, &whole(&s.u.reg), &s.u.reg, 1469);
    for (n, e) in list.iter().step_by(13).enumerate() {
        s.u.reg.put(copy(e, 200 + n as u64, (2, 1)));
    }
    same("Ethereum с копиями", &s.c, &whole(&s.u.reg), &s.u.reg, 2011);
}

/// Каждый пул записи — в одной причине, и рёбер не больше годных.
#[tokio::test]
async fn every_pool_left_out_has_a_reason() {
    let s = scene(false).await;
    let mut w = s.start();
    let g = s.round(&mut w).graph;
    let mut c = s.c.clone();
    c.universe = true;
    graph_why::note(&c, w.why);
    let v = graph_why::last(&c, &g);
    let n = |k: &str| v[k].as_u64().unwrap();
    let all = ["good", "invalid", "asleep", "off", "no_depth", "market_wait", "shallow"].map(n);
    println!("Ethereum: {v}");
    assert_eq!(all.iter().sum::<u64>(), s.u.reg.snapshot().len() as u64);
    assert!(n("edges") <= n("good") && n("shallow") > 0 && n("lonely") > 0);
}

#[tokio::test]
async fn waiting_pool_goes_first_and_coins_share_seats() {
    let s = scene(false).await;
    let (g, _) = s.full().publish(PER_EDGE);
    let (mut r, mut b) = (Rates::new(&g, s.u.reg.depth()), Bounds::new(&g));
    let t = Table::new(&s.c, &g, &mut b);
    let mut by: HashMap<PoolRef, Vec<usize>> = HashMap::new();
    for i in 0..g.len() {
        by.entry(g.edge(i).entry.pool.reference.clone()).or_default().push(i);
    }
    let refs: Vec<&PoolRef> = by.keys().collect();
    let now = Instant::now();
    let order = queue(&refs, &by, &HashMap::new(), (&t, now));
    assert!(order.windows(2).all(|w| t.cost(w[0]) <= t.cost(w[1])), "хаб раньше прочих");
    let hub = by[&WETH_USDT][0];
    assert_ne!(order[0], hub);
    let since = HashMap::from([(WETH_USDT, now - Duration::from_secs(5))]);
    assert_eq!(queue(&refs, &by, &since, (&t, now))[0], hub, "дольше ждавший не первый");
    // Срок вышел — все пулы остаются в очереди.
    let (_, _, left) = cycle_short::run((&s.c, &g), &t, &mut r, &order, &bar(now));
    assert_eq!(left, order);

    let (mut found, _, _) = cycle_short::run((&s.c, &g), &t, &mut r, &order, &bar(later()));
    let coins = |x: &cycle_short::Short| x.steps(&g).iter().map(|s| s.1).collect::<Vec<Address>>();
    let sets = |v: &[cycle_short::Short], n: usize| {
        let base = BaseSet { listed: [universe_rate_common::WETH].into(), loan: false };
        let one = |i: usize| {
            let mut c = coins(&v[i]);
            c.sort();
            c
        };
        base.top(v, coins, n).into_iter().map(one).collect::<HashSet<_>>().len()
    };
    let all = sets(&found, usize::MAX);
    let cap = 20.min(all);
    found.sort_by(|a, b| b.rate.total_cmp(&a.rate));
    let before = sets(&found, cap);
    cycle_pick::sort(&mut found, |x| (0, true, x.rate), coins, |a, b| a.hops.cmp(&b.hops));
    let weth = |x: &&cycle_short::Short| x.rate >= 1.0 && coins(x).contains(&universe_rate_common::WETH);
    let good = found.iter().filter(weth).map(|x| {
        let mut c = coins(x);
        c.sort();
        c
    });
    let good = good.collect::<HashSet<_>>().len();
    println!("наборов монет {all}, на {cap} мест: прежде {before}, теперь {}", sets(&found, cap));
    assert!(sets(&found, cap) >= cap.min(good) && sets(&found, cap) >= before);
}
