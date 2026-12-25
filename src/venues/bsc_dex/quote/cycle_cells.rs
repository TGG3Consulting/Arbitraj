//! Файл: venues/bsc_dex/quote/cycle_cells.rs
//! Что делает: решение 668 — строгие верхи и курсы рёбер графа вселенной между проходами. Раньше проход считал их заново
//! по всем пулам (у V3 и StableSwap это обмен на каждую сторону). Число берётся из памяти, пока у пула то же поколение
//! состояния (pools/state_gen.rs) и блок и не менялись настройки; иначе считается как прежде. Поколение 0 (запись вне
//! реестра) и TWAMM Ekubo (курс зависит от времени) не хранятся. Помнятся только пулы последнего графа.
//! Владелец — память прохода (cycle_wait.rs Memory), замков нет. Кто вызывает: quote/cycle_uni_find.rs.
//! От чего зависит: quote/{cycle_bound, cycle_rate}.rs, pools/graph.rs. Настройки: нет.

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::{PoolRef, PoolState};

use super::super::fast_hash::FastMap;
use super::super::pools::graph::{Edge, Graph};
use super::cycle_bound::Bounds;
use super::cycle_rate::Rates;

/// Числа пула: поколение, блок, верх и курс по сторонам [вход встречный, вход монета]; None — ещё не считали.
struct Cell {
    stamp: (u64, u64),
    up: [Option<f64>; 2],
    course: [Option<Option<Decimal>>; 2],
}

/// Память чисел (см. шапку). Ключ — пул и его монета: у пула из нескольких пар рёбер несколько.
#[derive(Default)]
pub struct Cells {
    settings: u64,
    map: FastMap<(PoolRef, Address, Address), Cell>,
}

fn key(e: &Edge) -> (PoolRef, Address, Address) {
    (e.entry.pool.reference.clone(), e.a, e.b)
}

fn stamp(e: &Edge) -> Option<(u64, u64)> {
    let timed = matches!(&e.entry.pool.state, PoolState::Ekubo(d) if d.twamm.is_some());
    (e.entry.state_gen != 0 && !timed).then_some((e.entry.state_gen, e.entry.pool.block))
}

impl Cells {
    /// Известные числа — в память прохода. Принимает: граф, поколение настроек. Возвращает: сколько пулов взято. Ошибок нет.
    pub fn load(&self, g: &Graph, settings: u64, rates: &mut Rates, bounds: &mut Bounds) -> usize {
        if self.settings != settings {
            return 0;
        }
        let mut hits = 0;
        for i in 0..g.len() {
            let e = g.edge(i);
            let Some(c) = self.map.get(&key(e)).filter(|c| Some(c.stamp) == stamp(e)) else {
                continue;
            };
            hits += 1;
            bounds.r[i * 2..i * 2 + 2].copy_from_slice(&c.up);
            rates.rate[i * 2..i * 2 + 2].copy_from_slice(&c.course);
        }
        hits
    }

    /// Запомнить посчитанное проходом. Принимает: как load. Ошибок нет.
    pub fn save(&mut self, g: &Graph, settings: u64, rates: &Rates, bounds: &Bounds) {
        self.settings = settings;
        self.map.clear();
        for i in 0..g.len() {
            let e = g.edge(i);
            if let Some(stamp) = stamp(e) {
                let cell = Cell {
                    stamp,
                    up: [bounds.r[i * 2], bounds.r[i * 2 + 1]],
                    course: [rates.rate[i * 2], rates.rate[i * 2 + 1]],
                };
                self.map.insert(key(e), cell);
            }
        }
    }
}
