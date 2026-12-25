//! Файл: venues/bsc_dex/quote/cycle_bound.rs
//! Что делает: решение 564 (этап 5 DEX ↔ DEX, 4.3 проекта, В1, Б2(а)) — числа перебора кругов «лучшим первым»:
//! - Bounds — строгий верх отдачи ребра-стороны r_e (quote/bound_rate.rs rate, решение 372: выход ≤ r_e·x на любом
//!   входе, дробь округлена вверх ceil_dec) — память одного прохода по индексу ребра (как cycle_rate.rs Rates). Ребро
//!   без строгого верха (вид пула, крючок — bound_rate Err) — граница +∞: ветвь через него не отсекается никогда;
//! - mul_up — произведение в f64 с надбавкой вверх на каждое умножение (ошибка округления только в сторону верха;
//!   перевод Decimal → f64 — тоже с надбавкой); 0 × ∞ = 0 (пустой пул ничего не отдаёт);
//! - rest — верхняя граница остатка best_k(v → a): наибольшее произведение r_e по обходам из v в конечную вершину a
//!   не длиннее k рёбер (динамика по рёбрам слоями от a; обходы ⊇ простые пути — оценка сверху) и то же по курсам
//!   cycle_rate (только порядок очереди, не отсев). Стоимость — k × рёбер в k-окрестности a; один расчёт на конечную
//!   вершину за проход.
//!
//! Отсечение ветви (cycle_enum.rs) — только если произведение r_e пройденных рёбер × best_k < 1 — то же условие, что
//! строгий отсев решения 373 (ρ < 1, quote/bound_cycle.rs); курс — только порядок.
//! Кто вызывает: quote/cycle_enum.rs.
//! От чего зависит: quote/{bound_rate, cycle_rate}.rs, pools/graph.rs, ctx.rs.
//! Настройки: через bound_rate / cycle_rate — dex.v2_fee_pct [вид пула V2].

use std::collections::HashMap;

use alloy_primitives::Address;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::super::ctx::Ctx;
use super::super::pools::graph::Graph;
use super::bound_rate::{ceil_dec, rate};
use super::cycle_rate::Rates;

/// Надбавка вверх на одно умножение / перевод в f64 (несколько ulp — строгость верха).
const UP: f64 = 1.0 + 4.0 * f64::EPSILON;

/// Произведение верхов с округлением вверх; 0 × ∞ = 0. Ошибок нет.
pub fn mul_up(a: f64, b: f64) -> f64 {
    if a == 0.0 || b == 0.0 { 0.0 } else { a * b * UP }
}

/// Decimal → f64 вверх (нет числа — +∞). Ошибок нет.
pub fn up(d: Option<Decimal>) -> f64 {
    d.and_then(|x| x.to_f64()).map_or(f64::INFINITY, |x| if x <= 0.0 { 0.0 } else { x * UP })
}

/// Курс ребра-стороны в f64 (только порядок; нет курса — 0). Ошибок нет.
pub fn course(ctx: &Ctx, g: &Graph, rates: &mut Rates, i: usize, token_in: Address) -> f64 {
    rates.get(ctx, g, i, token_in).and_then(|d| d.to_f64()).unwrap_or(0.0)
}

/// Строгие верхи рёбер-сторон за проход.
pub struct Bounds {
    pub(super) r: Vec<Option<f64>>,
}

impl Bounds {
    /// Память на граф. Ошибок нет.
    pub fn new(g: &Graph) -> Bounds {
        Bounds { r: vec![None; g.len().saturating_mul(2)] }
    }

    /// Верх r_e ребра i при входе token_in (+∞ — строгого верха нет). Ошибок нет.
    pub fn edge(&mut self, ctx: &Ctx, g: &Graph, i: usize, token_in: Address) -> f64 {
        let e = g.edge(i);
        let slot = i * 2 + usize::from(token_in == e.entry.coin);
        if let Some(v) = self.r[slot] {
            return v;
        }
        let v = match rate(ctx, &e.entry, token_in) {
            Ok(r) => up(ceil_dec(r)),
            Err(_) => f64::INFINITY,
        };
        self.r[slot] = Some(v);
        v
    }
}

/// Верх остатка до конечной вершины: по вершине — (верх r_e, курс) лучшего обхода не длиннее k рёбер.
pub type Rest = HashMap<Address, (f64, f64)>;

/// Что делает: best_k(· → a) слоями от a (см. шапку). Принимает: окружение, граф, верхи, курсы, конечную вершину,
/// k (≥ 1). Возвращает: карту вершина → (верх, курс); у a — (1, 1). Ошибок нет.
pub fn rest(ctx: &Ctx, g: &Graph, b: &mut Bounds, rates: &mut Rates, a: Address, k: usize) -> Rest {
    let mut best: Rest = HashMap::new();
    best.insert(a, (1.0, 1.0));
    let mut layer: Vec<(Address, f64, f64)> = vec![(a, 1.0, 1.0)];
    for _ in 0..k {
        let mut next: HashMap<Address, (f64, f64)> = HashMap::new();
        for &(u, bu, ru) in &layer {
            for &i in g.edge_ids(u) {
                let v = g.edge(i).other(u);
                // Ребро v → u: вход — токен v.
                let bv = mul_up(b.edge(ctx, g, i, v), bu);
                let rv = course(ctx, g, rates, i, v) * ru;
                let slot = next.entry(v).or_insert((0.0, 0.0));
                slot.0 = slot.0.max(bv);
                slot.1 = slot.1.max(rv);
            }
        }
        layer.clear();
        for (v, (bv, rv)) in next {
            let slot = best.entry(v).or_insert((0.0, 0.0));
            // В следующий слой — только улучшившие оценку вершины (иначе их продолжения уже учтены).
            if bv > slot.0 || rv > slot.1 {
                slot.0 = slot.0.max(bv);
                slot.1 = slot.1.max(rv);
                layer.push((v, bv, rv));
            }
        }
        if layer.is_empty() {
            break;
        }
    }
    best
}
