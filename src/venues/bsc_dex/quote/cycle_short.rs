//! Файл: venues/bsc_dex/quote/cycle_short.rs
//! Что делает: решение 668 — прямой поиск кругов из двух и трёх пулов через изменённые пулы. Прежний перебор (cycle_enum.rs)
//! строил на каждый пул очередь ветвей и на каждую новую вершину — оценку остатка по всей окрестности; у хаба это тысячи
//! рёбер, и за срок прохода успевало меньше процента пулов. Здесь круг из трёх пулов через пул (a, b) — это общий сосед v
//! монет a и b: соседи лежат по порядку, у каждой пары монет готов лучший строгий верх, поэтому пара, которая и с лучшими
//! пулами отдаёт меньше вложенного, отбрасывается целиком.
//! Условие круга — как у прежнего перебора: площадка ликвидности — один раз, монеты не повторяются, произведение строгих
//! верхов не меньше 1 (cycle_bound.rs; сравнение с запасом на округление — только в сторону «оставить»).
//! Круг через несколько изменённых пулов выдаётся один раз — у первого из них по очереди.
//! Чистый счёт без узла и замков. Кто вызывает: quote/cycle_scan_uni.rs, tests/cycle_short_668.rs.
//! От чего зависит: quote/{cycle_short_table, cycle_bound, cycle_rate}.rs, pools/graph.rs, ctx.rs. Настройки: нет.

use std::time::Instant;

use alloy_primitives::Address;

use super::super::ctx::Ctx;
use super::super::pools::graph::Graph;
use super::cycle_bound::{course, mul_up};
use super::cycle_rate::Rates;
use super::cycle_short_table::{NONE, Table};

/// Наибольшая длина круга, которую находит прямой поиск.
pub const LEN: usize = 3;
/// Запас сравнения с единицей: порядок умножений у прежнего перебора другой, разница — единицы последнего знака f64.
const SLACK: f64 = 1.0 + 64.0 * f64::EPSILON;

/// Круг: шаги (ребро, вход — монета `b` ребра), курс и все ли стороны глубокие.
#[derive(Clone, Copy, Debug)]
pub struct Short {
    pub hops: [(u32, bool); LEN],
    pub len: u8,
    pub rate: f64,
    pub deep: bool,
}

impl Short {
    /// Шаги в виде прежнего перебора: (ребро, токен входа). Ошибок нет.
    pub fn steps(&self, g: &Graph) -> Vec<(usize, Address)> {
        let one = |&(i, back): &(u32, bool)| {
            let e = g.edge(i as usize);
            (i as usize, if back { e.b } else { e.a })
        };
        self.hops[..usize::from(self.len)].iter().map(one).collect()
    }
}

/// Числа поиска.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    /// Пройдено рёбер, просмотрено пар «сосед», отброшено верхом целиком, найдено кругов.
    pub starts: u64,
    pub looked: u64,
    pub pruned: u64,
    pub found: u64,
}

/// Что делает: круги длиной до `max_len` (не больше LEN) через рёбра `starts` по порядку. Принимает: окружение, граф,
/// таблицу, курсы, срок. Возвращает: круги, числа, непройденные рёбра (срок). Ошибок нет.
pub fn run(
    (ctx, g): (&Ctx, &Graph),
    t: &Table,
    rates: &mut Rates,
    starts: &[usize],
    (max_len, deadline): (usize, Instant),
) -> (Vec<Short>, Stats, Vec<usize>) {
    let mut st = Stats::default();
    let mut out: Vec<Short> = Vec::new();
    let mut turn = vec![NONE; g.len()];
    for (n, &i) in starts.iter().enumerate().rev() {
        turn[i] = n as u32;
    }
    let mut done = starts.len();
    for (n, &i) in starts.iter().enumerate() {
        if turn[i] != n as u32 {
            continue;
        }
        if n.is_multiple_of(16) && Instant::now() >= deadline {
            done = n;
            break;
        }
        st.starts += 1;
        let i = i as u32;
        let [a, b] = t.ends[i as usize];
        // Пул раньше по очереди уже выдал этот круг.
        let fresh = |j: u32| turn[j as usize] == NONE || turn[j as usize] > n as u32;
        let mut put = |hops: &[u32]| {
            for forward in [true, false] {
                if let Some(s) = close(t, a, hops, forward) {
                    out.push(s);
                }
            }
        };
        if let Some(x) = t.find(b, a).filter(|_| max_len >= 2) {
            for &j in t
                .list(x)
                .iter()
                .filter(|&&j| j != i && fresh(j) && t.apart(i, j))
            {
                put(&[i, j]);
            }
        }
        if max_len < LEN {
            continue;
        }
        let (ab, ba) = (t.side(i, a, true), t.side(i, a, false));
        let (few, many) = if t.near(a).len() <= t.near(b).len() {
            (a, b)
        } else {
            (b, a)
        };
        for x in t.near(few).iter().filter(|x| x.to != many && x.to != few) {
            let Some(y) = t.find(many, x.to) else {
                continue;
            };
            st.looked += 1;
            let (av, bv) = if few == a { (x, y) } else { (y, x) };
            let there = mul_up(mul_up(ab, bv.out), av.back) * SLACK >= 1.0;
            let round = mul_up(mul_up(av.out, bv.back), ba) * SLACK >= 1.0;
            if !there && !round {
                st.pruned += 1;
                continue;
            }
            for &j in t.list(bv).iter().filter(|&&j| fresh(j) && t.apart(i, j)) {
                for &k in t
                    .list(av)
                    .iter()
                    .filter(|&&k| fresh(k) && t.apart(i, k) && t.apart(j, k))
                {
                    put(&[i, j, k]);
                }
            }
        }
    }
    for s in &mut out {
        let steps = s.steps(g);
        s.rate = steps
            .iter()
            .map(|&(h, x)| course(ctx, g, rates, h, x))
            .product();
        s.deep = steps
            .iter()
            .all(|&(h, x)| rates.side(g, h, x).is_some_and(|d| d.1));
    }
    st.found = out.len() as u64;
    (out, st, starts[done..].to_vec())
}

/// Круг из рёбер `hops`, идущих по порядку от монеты `a`: вперёд или обратно. None — строгий верх меньше 1. Ошибок нет.
fn close(t: &Table, a: u32, hops: &[u32], forward: bool) -> Option<Short> {
    let mut s = Short {
        hops: [(0, false); LEN],
        len: hops.len() as u8,
        rate: 0.0,
        deep: false,
    };
    let (mut at, mut up) = (a, 1.0);
    for k in 0..hops.len() {
        let i = if forward {
            hops[k]
        } else {
            hops[hops.len() - 1 - k]
        };
        let back = t.ends[i as usize][1] == at;
        up = mul_up(up, t.up[i as usize][usize::from(back)]);
        s.hops[k] = (i, back);
        at = t.ends[i as usize][usize::from(!back)];
    }
    (up * SLACK >= 1.0).then_some(s)
}
