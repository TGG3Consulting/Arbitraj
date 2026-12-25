//! Файл: venues/bsc_dex/quote/cycle_short_keep.rs
//! Что делает: решение 668 — находки прямого поиска по наборам монет: у набора остаются `keep` лучших по курсу, прочие
//! только считаются. Наборы с плохой, ждущей и годной стороной, с глубокими и мелкими сторонами — раздельно: порядок мест
//! (cycle_pick.rs) ставит их врозь, и вариант, который займёт место, не вытеснит плохой с лучшим курсом. Так память
//! поиска ограничена числом наборов, а не вариантов, и ни один набор не теряется.
//! Кто вызывает: quote/cycle_short.rs. От чего зависит: quote/{cycle_bound, cycle_rate, cycle_wait}.rs, fast_hash.rs.
//! Настройки: нет.

use super::super::ctx::Ctx;
use super::super::fast_hash::FastMap;
use super::super::pools::graph::Graph;
use super::cycle_bound::course;
use super::cycle_rate::Rates;
use super::cycle_short::{LEN, Short};
use super::cycle_short_table::{NONE, Table};
use super::cycle_wait::BAD;

/// Курс, глубина и ярус стороны ребра.
type Side = (f64, bool, u8);

/// Варианты набора и наименьший курс, с которым ещё берут.
#[derive(Default)]
struct Row {
    list: Vec<Short>,
    floor: f64,
}

/// Находки прохода (см. шапку).
pub(super) struct Shelf {
    keep: usize,
    sides: Vec<[Option<Side>; 2]>,
    rows: FastMap<([u32; LEN], bool, u8), Row>,
    spare: u64,
}

fn best_first(a: &Short, b: &Short) -> std::cmp::Ordering {
    b.rate.total_cmp(&a.rate).then_with(|| a.hops.cmp(&b.hops))
}

impl Row {
    /// Оставить `keep` лучших. Возвращает: сколько убрано. Ошибок нет.
    fn trim(&mut self, keep: usize) -> u64 {
        if self.list.len() <= keep {
            return 0;
        }
        let gone = self.list.len() - keep;
        self.list.select_nth_unstable_by(keep, best_first);
        self.list.truncate(keep);
        self.floor = self.list.iter().map(|s| s.rate).fold(f64::INFINITY, f64::min);
        gone as u64
    }
}

impl Shelf {
    pub(super) fn new(edges: usize, keep: usize) -> Shelf {
        Shelf { keep: keep.max(1), sides: vec![[None; 2]; edges], rows: FastMap::default(), spare: 0 }
    }

    fn side(&mut self, (ctx, g): (&Ctx, &Graph), rates: &mut Rates, (i, back): (u32, bool)) -> Side {
        let n = i as usize;
        *self.sides[n][usize::from(back)].get_or_insert_with(|| {
            let e = g.edge(n);
            let t = if back { e.b } else { e.a };
            let deep = rates.side(g, n, t).is_some_and(|d| d.1);
            (course(ctx, g, rates, n, t), deep, rates.grade(ctx, g, n, t).unwrap_or(BAD))
        })
    }

    /// Принять находку: посчитать курс, глубину и ярус и положить к её набору. Ошибок нет.
    pub(super) fn put(&mut self, at: (&Ctx, &Graph), t: &Table, rates: &mut Rates, mut s: Short) {
        (s.rate, s.deep) = (1.0, true);
        let mut set = [NONE; LEN];
        for (coin, hop) in set.iter_mut().zip(s.hops).take(usize::from(s.len)) {
            let (rate, deep, tier) = self.side(at, rates, hop);
            (s.rate, s.deep, s.tier) = (s.rate * rate, s.deep && deep, s.tier.max(tier));
            *coin = t.ends[hop.0 as usize][usize::from(hop.1)];
        }
        set.sort_unstable();
        let row = self.rows.entry((set, s.deep, s.tier)).or_default();
        if s.rate < row.floor {
            self.spare += 1;
            return;
        }
        row.list.push(s);
        if row.list.len() >= self.keep.saturating_mul(2) {
            self.spare += row.trim(self.keep);
        }
    }

    /// Все оставшиеся и сколько отрезано. Ошибок нет.
    pub(super) fn take(mut self) -> (Vec<Short>, u64) {
        let mut out = Vec::new();
        for mut row in self.rows.into_values() {
            self.spare += row.trim(self.keep);
            out.append(&mut row.list);
        }
        (out, self.spare)
    }
}
