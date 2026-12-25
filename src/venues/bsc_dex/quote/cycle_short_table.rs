//! Файл: venues/bsc_dex/quote/cycle_short_table.rs
//! Что делает: решение 668 — граф прохода, разложенный для прямого поиска кругов (cycle_short.rs): монеты и площадки
//! ликвидности — номерами, рёбра монеты — подряд по соседу, у каждой пары монет — лучший строгий верх в обе стороны.
//! Строится раз на проход. Кто вызывает: quote/{cycle_scan_uni, cycle_short}.rs, tests/cycle_short_668.rs.
//! От чего зависит: quote/cycle_bound.rs, pools/graph.rs, fast_hash.rs, ctx.rs. Настройки: нет.

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::fast_hash::FastMap;
use super::super::pools::graph::Graph;
use super::cycle_bound::Bounds;

/// Номера нет.
pub(super) const NONE: u32 = u32::MAX;

/// Соседи одной монеты: сосед, отрезок рёбер, лучший верх «туда» и «обратно».
pub(super) struct Group {
    pub(super) to: u32,
    edges: std::ops::Range<u32>,
    pub(super) out: f64,
    pub(super) back: f64,
}

/// Граф прохода, разложенный для поиска: монеты и площадки — номерами, рёбра монеты — по соседу.
pub struct Table {
    /// Концы ребра и строгие верхи [вход a, вход b].
    pub(super) ends: Vec<[u32; 2]>,
    pub(super) up: Vec<[f64; 2]>,
    /// Площадки ликвидности ребра (вторая — NONE, если её нет).
    sites: Vec<[u32; 2]>,
    /// Рёбра монет подряд и группы соседей монеты.
    half: Vec<u32>,
    groups: Vec<Group>,
    first: Vec<u32>,
}

impl Table {
    /// Принимает: окружение, граф, строгие верхи прохода (недостающие считаются здесь). Ошибок нет.
    pub fn new(ctx: &Ctx, g: &Graph, bounds: &mut Bounds) -> Table {
        let mut nodes: FastMap<Address, u32> = FastMap::default();
        let mut places: FastMap<PoolRef, u32> = FastMap::default();
        let (mut ends, mut up, mut sites) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..g.len() {
            let e = g.edge(i);
            let mut node = |t: Address| {
                let n = nodes.len() as u32;
                *nodes.entry(t).or_insert(n)
            };
            ends.push([node(e.a), node(e.b)]);
            up.push([bounds.edge(ctx, g, i, e.a), bounds.edge(ctx, g, i, e.b)]);
            let mut place = |r: PoolRef| {
                let n = places.len() as u32;
                *places.entry(r).or_insert(n)
            };
            let one = place(e.entry.liquidity_site());
            sites.push([one, e.entry.second_liquidity_site().map_or(NONE, place)]);
        }
        let mut rows: Vec<(u32, u32, u32)> = Vec::with_capacity(ends.len() * 2);
        for (i, &[a, b]) in ends.iter().enumerate() {
            rows.push((a, b, i as u32));
            rows.push((b, a, i as u32));
        }
        rows.sort_unstable();
        let mut t = Table {
            ends,
            up,
            sites,
            half: rows.iter().map(|r| r.2).collect(),
            groups: Vec::new(),
            first: vec![0; nodes.len() + 1],
        };
        let mut at = 0;
        for list in rows.chunk_by(|x, y| (x.0, x.1) == (y.0, y.1)) {
            let (from, to) = (list[0].0, list[0].1);
            let best = |side: bool| {
                let all = list.iter().map(|r| t.side(r.2, from, side));
                all.fold(0.0, f64::max)
            };
            let group = Group {
                to,
                edges: at..at + list.len() as u32,
                out: best(true),
                back: best(false),
            };
            t.groups.push(group);
            t.first[from as usize + 1] = t.groups.len() as u32;
            at += list.len() as u32;
        }
        // Монета без рёбер в графе не бывает, но границы держим неубывающими.
        for n in 1..t.first.len() {
            t.first[n] = t.first[n].max(t.first[n - 1]);
        }
        t
    }

    /// Верх ребра `i`: вход — монета `from` (true) или другая (false). Ошибок нет.
    pub(super) fn side(&self, i: u32, from: u32, inward: bool) -> f64 {
        let i = i as usize;
        self.up[i][usize::from((self.ends[i][1] == from) == inward)]
    }

    pub(super) fn near(&self, n: u32) -> &[Group] {
        &self.groups[self.first[n as usize] as usize..self.first[n as usize + 1] as usize]
    }

    pub(super) fn find(&self, n: u32, to: u32) -> Option<&Group> {
        let list = self.near(n);
        list.binary_search_by_key(&to, |x| x.to)
            .ok()
            .map(|k| &list[k])
    }

    pub(super) fn list(&self, x: &Group) -> &[u32] {
        &self.half[x.edges.start as usize..x.edges.end as usize]
    }

    pub(super) fn apart(&self, i: u32, j: u32) -> bool {
        let (x, y) = (self.sites[i as usize], self.sites[j as usize]);
        !x.iter().any(|s| *s != NONE && y.contains(s))
    }

    /// Сколько соседей перебирает поиск через ребро `i`. Ошибок нет.
    pub fn cost(&self, i: usize) -> usize {
        let [a, b] = self.ends[i];
        self.near(a).len().min(self.near(b).len())
    }
}
