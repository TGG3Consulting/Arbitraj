//! Файл: venues/bsc_dex/quote/cycle_enum.rs
//! Что делает: решение 564 (этап 5 DEX ↔ DEX, 4.3 проекта; С12, К14, Б2(а), В1, Г3) — ОДИН перебор кругов на оба режима
//! (кошелёк и займ) только через ИЗМЕНИВШИЕСЯ пулы, «лучшим первым»:
//! - для ребра изменённого пула p (токены a, b; обе стороны) ищутся пути b → … → a длиной ≤ dex_dex.max_cycle_len − 1
//!   — это все круги через p; повторы (круг через несколько изменённых пулов) отсекает канонический ключ (шаги (пул,
//!   токен входа), повёрнутые к наименьшему — тот же смысл, что ключ ядра core/cycle_state.rs key; база не входит);
//! - правила круга — как у прежнего перебора (quote/cycle_rank.rs): площадка ликвидности пула в круге один раз,
//!   внутренние токены не повторяются;
//! - порядок очереди — курс префикса (cycle_rate, спот × (1 − комиссия)) × курс остатка best_k (cycle_bound.rs rest) —
//!   только порядок, никого не отсекает;
//! - отсечение ветви — ТОЛЬКО по строгой границе: (произведение r_e пройденных рёбер) × best_k по r_e < 1 (В1; ребро без
//!   строгого верха — +∞, ветвь не отсекается); круг с ρ < 1 не выдаётся (тот же отсев, что решение 373);
//! - пределы (Г3): раскрытых ветвей на изменённый пул — dex_dex.enum_max_branches, время прохода — dex_dex.enum_max_ms
//!   (срок — у вызывающего). Достигнут предел ветвей — хвост очереди (ветви с наименьшим курсом) отрезается и
//!   считается (Stats.cut, cut_pools); достигнут срок — отрезана текущая очередь, необработанные изменённые пулы
//!   возвращаются вызывающему (идут в следующий проход — не теряются молча).
//!
//! Чистый счёт без узла и замков; вызывается в потоке счёта (quote/cpu.rs, ярус Background — venue.rs dex_cycles).
//! Кто вызывает: quote/cycle_scan_uni.rs; тесты (tests/dexdex_enum.rs).
//! От чего зависит: quote/{cycle_bound, cycle_rate, cycle_rank (key)}.rs, pools/graph.rs, ctx.rs.
//! Настройки: читает вызывающий — dex_dex.max_cycle_len, dex_dex.enum_max_branches, dex_dex.enum_max_ms [bsc_dex].

use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::time::Instant;

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::pools::graph::Graph;
use super::cycle_bound::{self, Bounds, Rest, mul_up};
use super::cycle_rate::Rates;

/// Найденный круг: шаги (ребро, токен входа) от токена изменённого пула, курс круга (порядок), все стороны глубокие,
/// канонический ключ.
pub struct Found {
    pub hops: Vec<(usize, Address)>,
    pub rate: f64,
    pub deep: bool,
    pub key: Vec<u8>,
}

/// Числа прохода (журнал прохода и замер этапа 5).
#[derive(Debug, Default, Clone)]
pub struct Stats {
    /// Изменённых рёбер обработано / раскрыто ветвей / отсечено строгой границей / отрезано пределами.
    pub starts: u64,
    pub expanded: u64,
    pub pruned: u64,
    pub cut: u64,
    /// Изменённых рёбер, у которых сработал предел ветвей; проход остановлен сроком.
    pub cut_pools: u64,
    pub timed_out: bool,
    /// Кругов найдено (без повторов) и наибольшее число кругов на одно изменённое ребро.
    pub found: u64,
    pub max_per_pool: u64,
}

/// Пределы прохода.
pub struct Limits {
    pub max_len: usize,
    pub branches: u64,
    pub deadline: Instant,
}

/// Ветвь очереди «лучшим первым».
struct Branch {
    pri: f64,
    node: Address,
    hops: Vec<(usize, Address)>,
    bound: f64,
    rate: f64,
}

// Порядок очереди — только по приоритету (полный порядок f64 total_cmp).
impl PartialEq for Branch {
    fn eq(&self, o: &Self) -> bool { self.pri.total_cmp(&o.pri) == Ordering::Equal }
}
impl Eq for Branch {}
impl PartialOrd for Branch {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> { Some(self.cmp(o)) }
}
impl Ord for Branch {
    fn cmp(&self, o: &Self) -> Ordering { self.pri.total_cmp(&o.pri) }
}

/// Что делает: перебор кругов через рёбра `starts` (см. шапку). Принимает: окружение, граф, курсы и верхи прохода,
/// рёбра изменённых пулов, пределы. Возвращает: круги, числа, необработанные рёбра (срок). Ошибок нет.
pub fn run(
    ctx: &Ctx,
    g: &Graph,
    (rates, bounds): (&mut Rates, &mut Bounds),
    starts: &[usize],
    lim: &Limits,
) -> (Vec<Found>, Stats, Vec<usize>) {
    let mut st = Stats::default();
    let mut out: Vec<Found> = Vec::new();
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    let mut rests: HashMap<Address, Rest> = HashMap::new();
    let k = lim.max_len.saturating_sub(1).max(1);
    for (n, &i) in starts.iter().enumerate() {
        if Instant::now() >= lim.deadline {
            st.timed_out = true;
            st.found = out.len() as u64;
            return (out, st, starts[n..].to_vec());
        }
        st.starts += 1;
        let before = out.len();
        let e = g.edge(i);
        let mut expanded = 0u64;
        for from in [e.a, e.b] {
            if let Entry::Vacant(v) = rests.entry(from) {
                v.insert(cycle_bound::rest(ctx, g, bounds, rates, from, k));
            }
            let rest = &rests[&from];
            let w = (ctx, g, &mut *rates, &mut *bounds, rest, lim);
            if !walk(w, (i, from), &mut expanded, &mut st, (&mut seen, &mut out)) {
                st.timed_out = true;
                st.max_per_pool = st.max_per_pool.max((out.len() - before) as u64);
                st.found = out.len() as u64;
                return (out, st, starts[n + 1..].to_vec());
            }
        }
        st.max_per_pool = st.max_per_pool.max((out.len() - before) as u64);
    }
    st.found = out.len() as u64;
    (out, st, Vec::new())
}

type Env<'a> = (&'a Ctx, &'a Graph, &'a mut Rates, &'a mut Bounds, &'a Rest, &'a Limits);

/// Очередь одного направления изменённого ребра. Возвращает: false — истёк срок прохода. Ошибок нет.
fn walk(
    (ctx, g, rates, bounds, rest, lim): Env<'_>,
    (i, from): (usize, Address),
    expanded: &mut u64,
    st: &mut Stats,
    (seen, out): (&mut HashSet<Vec<u8>>, &mut Vec<Found>),
) -> bool {
    let to = g.edge(i).other(from);
    let b0 = bounds.edge(ctx, g, i, from);
    let r0 = cycle_bound::course(ctx, g, rates, i, from);
    let Some(&(rb, rr)) = rest.get(&to) else { return true };
    if mul_up(b0, rb) < 1.0 {
        st.pruned += 1;
        return true;
    }
    let mut heap = BinaryHeap::new();
    heap.push(Branch { pri: r0 * rr, node: to, hops: vec![(i, from)], bound: b0, rate: r0 });
    while let Some(br) = heap.pop() {
        *expanded += 1;
        st.expanded += 1;
        if *expanded > lim.branches {
            st.cut += 1 + heap.len() as u64;
            st.cut_pools += 1;
            return true;
        }
        if st.expanded.is_multiple_of(64) && Instant::now() >= lim.deadline {
            st.cut += 1 + heap.len() as u64;
            return false;
        }
        let used: Vec<PoolRef> = br
            .hops
            .iter()
            .flat_map(|&(j, _)| {
                let en = &g.edge(j).entry;
                std::iter::once(en.liquidity_site()).chain(en.second_liquidity_site())
            })
            .collect();
        let last = br.hops.len() + 1 >= lim.max_len;
        for &j in g.edge_ids(br.node) {
            let en = &g.edge(j).entry;
            if used.contains(&en.liquidity_site()) || en.second_liquidity_site().is_some_and(|s| used.contains(&s)) {
                continue;
            }
            let next = g.edge(j).other(br.node);
            let nb = mul_up(br.bound, bounds.edge(ctx, g, j, br.node));
            if next == from {
                if nb < 1.0 {
                    st.pruned += 1;
                    continue;
                }
                let mut hops = br.hops.clone();
                hops.push((j, br.node));
                let key = canon(g, &hops);
                if seen.insert(key.clone()) {
                    let rate = br.rate * cycle_bound::course(ctx, g, rates, j, br.node);
                    let deep = hops.iter().all(|&(h, t)| rates.side(g, h, t).is_some_and(|s| s.1));
                    out.push(Found { hops, rate, deep, key });
                }
                continue;
            }
            if last || next == br.node || br.hops.iter().any(|&(_, t)| t == next) {
                continue;
            }
            let Some(&(rb, rr)) = rest.get(&next) else { continue };
            if mul_up(nb, rb) < 1.0 {
                st.pruned += 1;
                continue;
            }
            let rate = br.rate * cycle_bound::course(ctx, g, rates, j, br.node);
            let mut hops = br.hops.clone();
            hops.push((j, br.node));
            heap.push(Branch { pri: rate * rr, node: next, hops, bound: nb, rate });
        }
    }
    true
}

/// Канонический ключ круга: байты шагов (пул, токен входа), повёрнутые к наименьшему шагу. Ошибок нет.
pub fn canon(g: &Graph, hops: &[(usize, Address)]) -> Vec<u8> {
    let parts: Vec<Vec<u8>> = hops.iter().map(|h| super::cycle_rank::key(g, std::slice::from_ref(h))).collect();
    let start = (0..parts.len()).min_by_key(|&i| &parts[i]).unwrap_or(0);
    parts[start..].iter().chain(&parts[..start]).flatten().copied().collect()
}
