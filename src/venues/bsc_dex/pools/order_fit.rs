//! Файл: venues/bsc_dex/pools/order_fit.rs
//! Что делает: решение 581 (Б1, В1) — поместится ли формула пула в чтение перед сделкой: её вызовы едут только на
//! свободных местах последних частей лесенки покупки и продажи (pools/order_read.rs Rider), мест — от dex.load_batch.
//! Считает фоновое чтение по своему же состоянию: не хватает мест и от этого доказанных точек станет меньше — причина
//! у пула на экране (pools/pool_note.rs FIT) и одна запись журнала на пул с нужным числом; хватает — причина снимается.
//! Запросов к узлу нет. N — наименьшая ширина не меньше обеих лесенок, при которой помещаются все нужные вызовы.
//! Кто вызывает: загрузчики видов (Full): pools/{yield_basis_quotes, fluid_lite_levels, llamma_quotes, ambient_levels}.rs.
//! От чего зависит: pools/order_read.rs (room), pools/load_batch.rs (batch), pools/pool_note.rs.
//! Настройки: dex.load_batch.

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::order_read::{KIND, room};
use super::pool_note::{self, FIT};

/// Сколько попутчиков едет с лесенками `sizes` (покупка, продажа) при части `width`. Ошибок нет.
pub fn seats(sizes: [usize; 2], width: usize) -> usize {
    sizes.iter().filter(|n| **n > 0).map(|n| room(*n, width)).sum()
}

/// Наименьшая ширина части больше `width`, при которой помещаются `k` попутчиков. Ошибок нет.
pub fn need(sizes: [usize; 2], k: usize, width: usize) -> usize {
    let from = (width + 1).max(sizes[0]).max(sizes[1]);
    (from..=from + k).find(|w| seats(sizes, *w) >= k).unwrap_or(from + k)
}

/// Проверка пула (см. шапку). Принимает: окружение, id DEX, пул, размеры лесенок, сколько вызовов у формулы (0 — формулы
/// нет), метку состояния (сменилась — N считается заново: у LLAMMA active_band, у Ambient слово цены) и «остаются ли
/// доказанные точки, если приехали первые k вызовов» (растёт с k). Ошибок нет.
pub(super) async fn check(
    ctx: &Ctx,
    id: &str,
    r: &PoolRef,
    sizes: [usize; 2],
    asks: usize,
    mark: i64,
    holds: impl Fn(usize) -> bool,
) {
    let Ok(width) = super::load_batch::batch(ctx) else {
        return;
    };
    let seats = seats(sizes, width);
    if sizes == [0; 2] || seats >= asks || holds(seats) {
        return pool_note::clear(ctx, r, FIT);
    }
    let given = format!("задано {width}");
    if pool_note::get(ctx, r, FIT).is_some_and(|(m, t)| m == mark && t.ends_with(&given)) {
        return;
    }
    let (mut lo, mut hi) = (seats + 1, asks);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if holds(mid) { hi = mid } else { lo = mid + 1 }
    }
    let n = need(sizes, lo, width);
    let text = format!("перед сделкой — лесенка: формула не помещается в пачку (dex.load_batch): нужно {n}, {given}");
    if pool_note::set(ctx, r, FIT, mark, text.clone()) {
        ctx.log(Level::Warn, KIND, format!("{id} {r:?}: {text} (решение 581)"), None).await;
    }
}
