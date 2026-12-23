//! Файл: venues/bsc_dex/quote/cycle_uni_grade.rs
//! Что делает: решение 606 — оценка сторон (решение 583, часть F: quote/cycle_grade.rs) в отборе кругов ВСЕЛЕННОЙ. Раньше
//! круги памяти прохода (quote/cycle_wait.rs) отбирались только по глубине и курсу: круг через выключенную DEX, снятую
//! сверкой или заблокированную сторону занимал место dex_dex.max_cycles, хотя select его отвергнет, а годный не считался.
//! - mark: ярус каждого круга памяти — худшая из его сторон: плохая — круг не считается, но остаётся в памяти (сторона
//!   исправилась — следующий проход вернёт его без нового перебора); ждущая (сверки, газа, налога стороны нет) — после
//!   всех годных; годная — порядок прежний. Оценка от базы не зависит, поэтому один раз на круг, а не в выборе базы;
//! - оценка стороны — из памяти, раз за проход (cycle_rate.rs Rates::grade), запросов к узлу нет;
//! - пул круга отложен (нет в снимке) — его сторона не оценивается, круг ведёт себя как раньше;
//! - число плохих и ждущих кругов и пример причины — в строку итога прохода (cycle_tally.rs graded).
//!
//! Кто вызывает: quote/cycle_scan_uni.rs. От чего зависит: quote/{cycle_grade, cycle_rate, cycle_wait}.rs, pools/graph.rs.
//! Настройки: через cycle_grade.rs.

use std::collections::HashMap;

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;
use super::super::pools::depth_book::label;
use super::super::pools::graph::Graph;
use super::cycle_grade::{GOOD, WAIT};
use super::cycle_rate::Rates;
use super::cycle_wait::{BAD, Memory};

/// Итог оценки кругов памяти: плохих, ждущих, пример причины плохой стороны.
#[derive(Debug, Default, PartialEq)]
pub struct Graded {
    pub bad: u64,
    pub waiting: u64,
    pub example: Option<String>,
}

/// Ребро шага: пул `r`, вход `t`, выход `next`. None — пула нет в снимке графа. Ошибок нет.
pub fn edge_at(g: &Graph, by_ref: &HashMap<PoolRef, Vec<usize>>, r: &PoolRef, t: Address, next: Address) -> Option<usize> {
    by_ref.get(r)?.iter().copied().find(|&i| {
        let e = g.edge(i);
        (e.a == t && e.b == next) || (e.b == t && e.a == next)
    })
}

/// Ярусы кругов памяти (см. шапку). Принимает: окружение, граф, пул → рёбра, курсы прохода с оценкой, память. Ошибок нет.
pub fn mark(ctx: &Ctx, g: &Graph, by_ref: &HashMap<PoolRef, Vec<usize>>, rates: &mut Rates, m: &mut Memory) -> Graded {
    let mut out = Graded::default();
    for k in m.kept.values_mut() {
        k.tier = GOOD;
        let n = k.steps.len();
        for (j, (r, t)) in k.steps.iter().enumerate() {
            let Some(i) = edge_at(g, by_ref, r, *t, k.steps[(j + 1) % n].1) else { continue };
            match rates.grade(ctx, g, i, *t) {
                Ok(tier) => k.tier = k.tier.max(tier),
                Err(why) => {
                    k.tier = BAD;
                    let text = format!("{}: {why}", label(r));
                    // Память без порядка — пример один и тот же от прохода к проходу: наименьший текст.
                    if out.example.as_ref().is_none_or(|x| text < *x) {
                        out.example = Some(text);
                    }
                    break;
                }
            }
        }
        out.bad += u64::from(k.tier == BAD);
        out.waiting += u64::from(k.tier == WAIT);
    }
    out
}
