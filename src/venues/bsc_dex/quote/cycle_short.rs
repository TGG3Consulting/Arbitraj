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
//! От чего зависит: quote/{cycle_short_table, cycle_short_keep, cycle_bound, cycle_rate}.rs, pools/graph.rs, ctx.rs. Настройки: нет.

use std::time::Instant;

use alloy_primitives::Address;

use super::super::ctx::Ctx;
use super::super::pools::graph::Graph;
use super::cycle_bound::mul_up;
use super::cycle_rate::Rates;
use super::cycle_short_keep::Shelf;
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
    /// Ярус круга (решение 606): наибольший у его сторон; BAD — есть плохая.
    pub tier: u8,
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
    /// Пройдено рёбер, просмотрено пар «сосед», отброшено верхом целиком, найдено кругов, из них сверх мест набора.
    pub starts: u64,
    pub looked: u64,
    pub pruned: u64,
    pub found: u64,
    pub spare: u64,
}

/// Пределы поиска: длина круга (не больше LEN), вариантов одного набора монет, срок.
#[derive(Clone, Copy)]
pub struct Bar {
    pub len: usize,
    pub keep: usize,
    pub end: Instant,
}

/// Что делает: круги через рёбра `starts` по порядку. Курс, глубина и ярус круга считаются сразу, у набора монет остаются
/// `keep` лучших (cycle_short_keep.rs) — находок у хабов с пулами без строгого верха сотни тысяч. Принимает: окружение,
/// граф, таблицу, курсы, рёбра, пределы. Возвращает: круги, числа, рёбра, которые срок не дал пройти до конца. Ошибок нет.
pub fn run(
    (ctx, g): (&Ctx, &Graph),
    t: &Table,
    rates: &mut Rates,
    starts: &[usize],
    bar: &Bar,
) -> (Vec<Short>, Stats, Vec<usize>) {
    let mut st = Stats::default();
    let mut shelf = Shelf::new(g.len(), bar.keep);
    let mut turn = vec![NONE; g.len()];
    for (n, &i) in starts.iter().enumerate().rev() {
        turn[i] = n as u32;
    }
    let (mut done, mut tick) = (starts.len(), 0u32);
    // Часы — раз в 64 обращения.
    let mut late = || {
        tick = tick.wrapping_add(1);
        tick.is_multiple_of(64) && Instant::now() >= bar.end
    };
    for (n, &i) in starts.iter().enumerate() {
        if turn[i] != n as u32 {
            continue;
        }
        if (n == 0 && Instant::now() >= bar.end) || late() {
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
                    st.found += 1;
                    shelf.put((ctx, g), t, rates, s);
                }
            }
            late()
        };
        let two = t.find(b, a).filter(|_| bar.len >= 2);
        let two = two.into_iter().flat_map(|x| t.list(x));
        let mut stop = two.filter(|&&j| j != i && fresh(j) && t.apart(i, j)).any(|&j| put(&[i, j]));
        let (few, many) = if t.near(a).len() <= t.near(b).len() { (a, b) } else { (b, a) };
        let (ab, ba) = (t.side(i, a, true), t.side(i, a, false));
        let near = if bar.len < LEN { &[] } else { t.near(few) };
        for x in near.iter().filter(|x| x.to != many && x.to != few) {
            let Some(y) = t.find(many, x.to).filter(|_| !stop) else {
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
            stop = t.list(bv).iter().filter(|&&j| fresh(j) && t.apart(i, j)).any(|&j| {
                let last = t.list(av).iter().filter(|&&k| fresh(k) && t.apart(i, k) && t.apart(j, k));
                last.copied().any(|k| put(&[i, j, k]))
            });
        }
        if stop {
            // Найденное остаётся; пул пройдёт заново первым.
            done = n;
            break;
        }
    }
    let (out, spare) = shelf.take();
    st.spare = spare;
    (out, st, starts[done..].to_vec())
}

/// Круг из рёбер `hops`, идущих по порядку от монеты `a`: вперёд или обратно. None — строгий верх меньше 1. Ошибок нет.
fn close(t: &Table, a: u32, hops: &[u32], forward: bool) -> Option<Short> {
    let mut s = Short { hops: [(0, false); LEN], len: hops.len() as u8, rate: 0.0, deep: false, tier: 0 };
    let (mut at, mut up) = (a, 1.0);
    for k in 0..hops.len() {
        let i = if forward { hops[k] } else { hops[hops.len() - 1 - k] };
        let back = t.ends[i as usize][1] == at;
        up = mul_up(up, t.up[i as usize][usize::from(back)]);
        s.hops[k] = (i, back);
        at = t.ends[i as usize][usize::from(!back)];
    }
    (up * SLACK >= 1.0).then_some(s)
}
