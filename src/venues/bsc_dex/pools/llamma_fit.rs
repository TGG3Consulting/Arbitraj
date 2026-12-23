//! Файл: venues/bsc_dex/pools/llamma_fit.rs
//! Что делает: решение 581 (Б1, В1) — сколько точек лесенки LLAMMA покрывает формула по части полос окна:
//! - near — порядок чтения полос: ближние к active_band первыми;
//! - proven — сколько первых точек каждой стороны доказано (math/ladder_proof.rs prefix);
//! - fit — сколько вызовов у формулы и хватит ли первых k из них (pools/order_fit.rs: ширина dex.load_batch).
//!
//! Кто вызывает: pools/llamma_order.rs, pools/llamma_quotes.rs.
//! От чего зависит: pools/{llamma_formula, llamma_order}.rs, math/{ladder_proof, llamma_v1}.rs, core/types/llamma.rs.
//! Настройки: нет.

use alloy_primitives::U256;

use crate::core::types::llamma::{Formula, State};

use super::super::math::ladder_proof::{Got, prefix};
use super::super::math::llamma_v1::around;
use super::llamma_formula::{proof_out, proof_points};
use super::llamma_order::HEAD;

/// Полосы lo..=hi, ближние к active — первыми. Ошибок нет.
pub(super) fn near(active: i64, lo: i64, hi: i64) -> Vec<i64> {
    let mut all: Vec<i64> = (lo..=hi).collect();
    all.sort_by_key(|n| (n - active).abs());
    all
}

/// Сколько вызовов у формулы состояния `s` и остаются ли все доказанные точки, если приехали первые k из них
/// (pools/order_fit.rs). Ошибок нет.
pub(super) fn fit(s: &State, min_out: U256) -> (usize, impl Fn(usize) -> bool + '_) {
    let f = s.formula.as_deref().filter(|_| s.exact.contains(&true));
    let order = f.and_then(|f| around(f.bands_at).map(|(lo, hi)| near(f.bands_at[0], lo, hi))).unwrap_or_default();
    let all = if order.is_empty() { 0 } else { HEAD + 2 * order.len() };
    let holds = move |k: usize| {
        let (Some(f), Some(n)) = (f, k.checked_sub(HEAD).map(|n| n / 2).filter(|n| *n > 0)) else {
            return false;
        };
        let part = &order[..n.min(order.len())];
        let (lo, hi) = part.iter().fold((i64::MAX, i64::MIN), |(l, h), n| (l.min(*n), h.max(*n)));
        let cut = |n: i64| usize::try_from(n - f.first_band).unwrap_or_default();
        let bands = f.bands.get(cut(lo)..=cut(hi)).unwrap_or_default().to_vec();
        let now = proven(s, &Formula { first_band: lo, bands, ..f.clone() }, false, min_out);
        (0..2).all(|i| !s.exact[i] || now[i] >= s.proven[i])
    };
    (all, holds)
}

/// Сколько первых точек каждой стороны доказано; full — окно полос прочитано целиком, иначе ответ None — нехватка полосы.
pub fn proven(s: &State, f: &Formula, full: bool, min_out: U256) -> [usize; 2] {
    [0, 1].map(|side| {
        let cap = s.partial_cap[side];
        prefix(&proof_points(&s.levels[side], cap, f, side), min_out, |x| match proof_out(cap, f, side, x) {
            Some(v) => Got::Out(v),
            None if full => Got::Revert,
            None => Got::Missing,
        })
    })
}
