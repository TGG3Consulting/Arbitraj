//! Файл: venues/bsc_dex/quote/cycle_pick.rs
//! Что делает: решение 668 — какие круги идут к расчёту и в память. Мест на базу — dex_dex.max_cycles; раньше их занимали
//! подряд лучшие по курсу, а у пары с десятком пулов вариантов сотни, и все места уходили двум-трём монетам. Теперь круги
//! с одним набором монет встают в очередь: сначала лучший круг каждого набора, затем вторые, третьи. Очередь — только для
//! кругов с курсом не ниже 1 (по цене с комиссией возвращают вложенное); круг с курсом ниже 1 — после всех них, по курсу.
//! Ярус (решение 606) и глубина сторон — как раньше, впереди очереди. Места, которые чужим наборам не нужны, достаются
//! тем же вариантам, что и прежде. BaseSet вынесен из cycle_wait.rs без изменения счёта мест.
//! Кто вызывает: quote/{cycle_wait, cycle_uni_find}.rs. От чего зависит: fast_hash.rs. Настройки: нет.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use super::super::fast_hash::FastMap;

/// Место круга в порядке: ярус, все ли стороны глубокие, курс.
pub type Rank = (u8, bool, f64);

/// Что делает: порядок кругов (см. шапку). Принимает: круги, место и монеты каждого, порядок при равенстве. Ошибок нет.
pub fn sort<T>(
    v: &mut Vec<T>,
    rank: impl Fn(&T) -> Rank,
    coins: impl Fn(&T) -> Vec<Address>,
    tie: impl Fn(&T, &T) -> Ordering,
) {
    v.sort_by(|a, b| {
        let (x, y) = (rank(a), rank(b));
        let class = x.0.cmp(&y.0).then(y.1.cmp(&x.1));
        class.then(y.2.total_cmp(&x.2)).then_with(|| tie(a, b))
    });
    let mut seen: FastMap<(u8, bool, Vec<Address>), u32> = FastMap::default();
    let mut turns: Vec<((u8, bool, u32), T)> = Vec::with_capacity(v.len());
    for x in v.drain(..) {
        let (tier, deep, rate) = rank(&x);
        let turn = if rate >= 1.0 {
            let mut set = coins(&x);
            set.sort_unstable();
            let n = seen.entry((tier, deep, set)).or_default();
            *n += 1;
            *n
        } else {
            u32::MAX
        };
        turns.push(((tier, !deep, turn), x));
    }
    // Устойчивая: внутри одной очереди порядок по курсу остаётся.
    turns.sort_by_key(|t| t.0);
    v.extend(turns.into_iter().map(|t| t.1));
}

/// Базы предела кругов (суды С-8-3, С-8-5): перечисленные и признак режима займа (прочие базы — один общий предел).
pub struct BaseSet {
    pub listed: HashSet<Address>,
    pub loan: bool,
}

impl BaseSet {
    /// Что делает: `cap` первых кругов на каждую перечисленную базу и `cap` общих на прочие базы займа (объединение, в
    /// порядке `v`). Счёт по базе — по всем кругам с ней: круг среди `cap` первых у базы t, если кругов с t до него
    /// меньше `cap`. Принимает: круги по порядку, монеты круга, предел. Возвращает: номера кругов. Ошибок нет.
    pub fn top<T>(&self, v: &[T], coins: impl Fn(&T) -> Vec<Address>, cap: usize) -> Vec<usize> {
        let mut seen: HashMap<Address, usize> = HashMap::new();
        let mut other = 0usize;
        let mut out = Vec::new();
        for (n, k) in v.iter().enumerate() {
            let toks: HashSet<Address> = coins(k).into_iter().collect();
            let listed: Vec<Address> = toks.iter().copied().filter(|t| self.listed.contains(t)).collect();
            let loan = self.loan && toks.len() > listed.len();
            let free = |t: &Address| seen.get(t).copied().unwrap_or(0) < cap;
            if listed.iter().any(free) || (loan && other < cap) {
                out.push(n);
            }
            for t in listed {
                *seen.entry(t).or_default() += 1;
            }
            other += usize::from(loan);
        }
        out
    }
}
