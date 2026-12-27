//! Файл: venues/bsc_dex/quote/side_trust.rs
//! Что делает: решение 698 — можно ли верить стороне пула, когда по ней берут курс монеты (quote/usd_path.rs). Отбор кругов плохие
//! стороны не брал (решение 583), а курс базы и газа шёл через любые пулы: пул-призрак, который обещает больше, чем в нём есть,
//! завышал и цену монеты, и свою же глубину. Факт 27.12.2026, бот Ethereum: frxETH дороже в 67 000 раз, KNC — в 20 000.
//! Ярусы — те же, что у отбора (cycle_grade.rs grade): GOOD — проверена, WAIT — ждёт проверки, REFUSED — плохая.
//! Кто вызывает: quote/usd_path.rs. От чего зависит: quote/{cycle_grade, cycle_rate}.rs. Настроек своих нет.

use alloy_primitives::Address;

use crate::core::types::Side;

use super::super::ctx::Ctx;
use super::super::pools::graph::Graph;
use super::cycle_grade::{GOOD, grade, slot};
use super::cycle_rate::Rates;

/// Почему круг не исполняется, когда курс его монеты взят только через непроверенные пулы.
pub const DOUBT: &str = "цена монеты круга известна только по пулам, которые ещё не прошли проверку";

/// Ярус «плохая»: в курс не берётся.
pub const REFUSED: u8 = u8::MAX;

impl Rates {
    /// Ярус стороны ребра i при входе token_in — раз на сторону за проход, замков не держит. Без оценки проверок (Rates без
    /// graded) — GOOD. Ошибок нет.
    pub fn trust(&self, ctx: &Ctx, g: &Graph, i: usize, token_in: Address) -> u8 {
        let Some(gr) = &self.grades else { return GOOD };
        let edge = g.edge(i);
        let e = &edge.entry;
        *self.trust[slot(edge, i, token_in)].get_or_init(|| {
            let side = if token_in == e.coin { Side::Sell } else { Side::Buy };
            grade(ctx, e, &gr.checks.pool_arc(&e.pool.reference), side).unwrap_or(REFUSED)
        })
    }
}
