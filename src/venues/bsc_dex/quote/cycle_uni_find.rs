//! Файл: venues/bsc_dex/quote/cycle_uni_find.rs
//! Что делает: решение 668 — какие круги нашёл проход вселенной (вынесено из cycle_scan_uni.rs). По порядку:
//! 1) строгие верхи и курсы неизменившихся пулов — из памяти (cycle_cells.rs);
//! 2) круги памяти с изменившимся пулом: в два-три пула уходят — поиск найдёт их заново; длиннее — сразу с новым курсом
//!    (верх стал меньше 1 — уходят): их перебор может до них в этом проходе не дойти;
//! 3) прямой поиск кругов в два-три пула через все изменившиеся пулы (cycle_short.rs);
//! 4) при dex_dex.max_cycle_len больше трёх — прежний перебор (cycle_enum.rs) на остатке срока, предел ветвей — его.
//!
//! Очередь: первым идёт пул, который ждёт дольше; при равенстве — у кого меньше соседей, хабы последними. Не пройденные
//! за срок ждут с прежним временем. В память идут только круги, которым в ней есть место (cycle_pick.rs): находок у
//! хабов на порядок больше, чем мест. Замков и узла нет.
//! Кто вызывает: quote/cycle_scan_uni.rs. От чего зависит: quote/{cycle_cells, cycle_short, cycle_short_table, cycle_enum,
//! cycle_pick, cycle_wait, cycle_uni_graph, cycle_uni_grade}.rs, pools/graph_why.rs.
//! Настройки: читает вызывающий — dex_dex.{max_cycle_len, enum_max_branches, enum_max_ms, max_cycles, max_cycles_memory}.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use serde_json::{Value, json};

use crate::core::types::PoolRef;

use super::super::pools::{graph::Graph, graph_why};
use super::cycle_bound::{self, Bounds, mul_up};
use super::cycle_enum::{self, Limits};
use super::cycle_pick::{self, BaseSet};
use super::cycle_rate::Rates;
use super::cycle_short::{self, Short};
use super::cycle_short_table::Table;
use super::cycle_uni_grade::edge_at;
use super::cycle_uni_graph::Prepared;
use super::cycle_wait::Memory;
use super::Quoting;

/// Пределы прохода: длина круга, ветвей на пул (длиннее трёх), мс, кругов на базу и в памяти.
pub struct Caps {
    pub len: usize,
    pub branches: u64,
    pub ms: u64,
    pub cycles: usize,
    pub memory: usize,
}

/// Итог: найдено кругов, мс, отрезано (ветвей, пулов), данные журнала.
pub struct Did {
    pub found: u64,
    pub ms: u64,
    pub cut: (u64, u64),
    pub text: String,
    pub data: Value,
}

/// Рёбра пулов по очереди: дольше ждущий, затем меньше соседей. Ошибок нет.
pub fn queue(
    refs: &[&PoolRef],
    by_ref: &HashMap<PoolRef, Vec<usize>>,
    since: &HashMap<PoolRef, Instant>,
    (t, now): (&Table, Instant),
) -> Vec<usize> {
    let mut v: Vec<(Instant, usize, usize)> = Vec::new();
    for r in refs {
        let at = since.get(r).copied().unwrap_or(now);
        v.extend(by_ref.get(r).into_iter().flatten().map(|&i| (at, t.cost(i), i)));
    }
    v.sort_unstable();
    v.into_iter().map(|x| x.2).collect()
}

/// Возраст самого давнего ожидания, мс. Ошибок нет.
fn oldest(since: &HashMap<PoolRef, Instant>) -> u64 {
    since.values().min().map_or(0, |x| x.elapsed().as_millis() as u64)
}

/// Номера находок, которым есть место в памяти: плохие стороны — отдельно, как в cycle_wait.rs due. Ошибок нет.
fn fit(q: &Quoting, p: &Prepared, rates: &mut Rates, list: &[Short], (b, caps): (&BaseSet, &Caps)) -> Vec<usize> {
    let g = &p.snap;
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for (n, s) in list.iter().enumerate() {
        let steps = s.steps(g);
        let tier = steps.iter().map(|&(i, t)| rates.grade(&q.ctx, g, i, t));
        match tier.collect::<Result<Vec<u8>, _>>() {
            Ok(v) => good.push((n, v.into_iter().max().unwrap_or(0))),
            Err(_) => bad.push((n, 0)),
        }
    }
    let mut out = Vec::new();
    for mut v in [good, bad] {
        let coins = |x: &(usize, u8)| list[x.0].steps(g).iter().map(|s| s.1).collect::<Vec<Address>>();
        let rank = |x: &(usize, u8)| (x.1, list[x.0].deep, list[x.0].rate);
        cycle_pick::sort(&mut v, rank, coins, |x, y| list[x.0].hops.cmp(&list[y.0].hops));
        let mut keep: HashSet<usize> = b.top(&v, coins, caps.memory).into_iter().take(caps.memory).collect();
        keep.extend(b.top(&v, coins, caps.cycles));
        out.extend(keep.into_iter().map(|k| v[k].0));
    }
    out
}

/// Что делает: находит круги прохода и кладёт их в память (см. шапку). Принимает: котировку вселенной, снимок и
/// изменения, курсы прохода, память, базы, пределы. Возвращает: итог. Ошибок нет.
pub fn run(q: &Quoting, p: &Prepared, rates: &mut Rates, m: &mut Memory, b: &BaseSet, caps: &Caps) -> Did {
    let (ctx, g, start) = (&q.ctx, &*p.snap, Instant::now());
    let (settings, end) = (ctx.settings.generation(), start + Duration::from_millis(caps.ms));
    let mut bounds = Bounds::new(g);
    let known = m.cells.load(g, settings, rates, &mut bounds);
    m.renew(&p.now, |k| {
        let n = k.steps.len();
        if n <= cycle_short::LEN {
            return None;
        }
        let (mut up, mut rate, mut deep) = (1.0, 1.0, true);
        for (j, (r, t)) in k.steps.iter().enumerate() {
            let i = edge_at(g, &p.by_ref, r, *t, k.steps[(j + 1) % n].1)?;
            up = mul_up(up, bounds.edge(ctx, g, i, *t));
            rate *= cycle_bound::course(ctx, g, rates, i, *t);
            deep &= rates.side(g, i, *t).is_some_and(|s| s.1);
        }
        (up >= 1.0).then_some((rate, deep))
    });
    let table = Table::new(ctx, g, &mut bounds);
    let now: Vec<&PoolRef> = p.now.iter().filter(|r| p.by_ref.contains_key(*r)).collect();
    let starts = queue(&now, &p.by_ref, &m.since, (&table, start));
    let coins: HashSet<Address> = starts.iter().flat_map(|&i| [g.edge(i).a, g.edge(i).b]).collect();
    let (list, st, left) = cycle_short::run((ctx, g), &table, rates, &starts, (caps.len, end));
    for n in fit(q, p, rates, &list, (b, caps)) {
        let steps = list[n].steps(g);
        put(m, g, &steps, (list[n].rate, list[n].deep), cycle_enum::canon(g, &steps));
    }
    // Не пройденные до срока — в отложенные с поколением 0 (перебираются на любом снимке).
    let name = |i: usize| g.edge(i).entry.pool.reference.clone();
    let left: HashSet<PoolRef> = left.into_iter().map(name).collect();
    for r in &left {
        m.pending.entry(r.clone()).or_insert((0, 0)).0 = 0;
    }
    let Memory { since, pending, .. } = &mut *m;
    since.retain(|r, _| pending.contains_key(r) && (left.contains(r) || !p.now.contains(r)));
    for r in pending.keys() {
        since.entry(r.clone()).or_insert(start);
    }
    let short_ms = start.elapsed().as_millis() as u64;
    let far = long(q, p, rates, (m, &mut bounds, &table), (caps, end));
    m.cells.save(g, settings, rates, &bounds);
    let data = json!({
        "changed": p.changed, "lag": p.lag, "pools": now.len(), "coins": coins.len(), "starts": st.starts,
        "looked": st.looked, "pruned": st.pruned, "timed_out": !left.is_empty(), "left": m.pending.len(),
        "oldest_ms": oldest(&m.since), "short_ms": short_ms, "short_found": st.found, "known": known,
        "long": {"starts": far.starts, "expanded": far.expanded, "pruned": far.pruned, "found": far.found,
            "timed_out": far.timed_out, "left": m.far.len(), "oldest_ms": oldest(&m.far)},
        "cut": far.cut, "cut_pools": far.cut_pools, "kept": m.kept.len(), "waiting": m.waiting(),
        "graph": graph_why::last(ctx, g),
    });
    let text = format!(
        " Изменившихся пулов пройдено {} (монет {}), ждут {}, дольше всех {} мс.",
        now.len() - left.len(), coins.len(), m.pending.len(), oldest(&m.since)
    );
    Did { found: st.found + far.found, ms: start.elapsed().as_millis() as u64, cut: (far.cut, far.cut_pools), text, data }
}

/// Круги длиннее трёх пулов — прежним перебором на остатке срока; пулы ждут своей очереди в Memory.far. Ошибок нет.
fn long(
    q: &Quoting,
    p: &Prepared,
    rates: &mut Rates,
    (m, bounds, t): (&mut Memory, &mut Bounds, &Table),
    (caps, deadline): (&Caps, Instant),
) -> cycle_enum::Stats {
    let (g, now) = (&*p.snap, Instant::now());
    if caps.len <= cycle_short::LEN {
        m.far.clear();
        return cycle_enum::Stats::default();
    }
    for r in &p.now {
        m.far.entry(r.clone()).or_insert(now);
    }
    m.far.retain(|r, _| p.by_ref.contains_key(r));
    let refs: Vec<&PoolRef> = m.far.keys().collect();
    let starts = queue(&refs, &p.by_ref, &m.far, (t, now));
    let lim = Limits { max_len: caps.len, branches: caps.branches, deadline };
    let (found, mut st, left) = cycle_enum::run(&q.ctx, g, (rates, bounds), &starts, &lim);
    let left: HashSet<&PoolRef> = left.iter().map(|&i| &g.edge(i).entry.pool.reference).collect();
    m.far.retain(|r, _| left.contains(r));
    st.found = 0;
    for f in found.into_iter().filter(|f| f.hops.len() > cycle_short::LEN) {
        st.found += 1;
        put(m, g, &f.hops, (f.rate, f.deep), f.key);
    }
    st
}

/// Круг — в память. Ошибок нет.
fn put(
    m: &mut Memory,
    g: &Graph,
    steps: &[(usize, Address)],
    (rate, deep): (f64, bool),
    key: Vec<u8>,
) {
    let steps = steps.iter().map(|&(i, t)| (g.edge(i).entry.pool.reference.clone(), t)).collect();
    m.found(key, steps, rate, deep);
}
