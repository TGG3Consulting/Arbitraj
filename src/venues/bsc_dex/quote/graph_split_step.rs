//! Файл: venues/bsc_dex/quote/graph_split_step.rs
//! Что делает: оценка одного шага сплита графа (вынесено из graph_split.rs решением 666, файл больше 200 строк): путь с
//! добавленным шагом сам по себе или вместе с долями, у которых с ним общий пул (решение 223), и проверка последнего
//! шага продажи на целую единицу токена.
//! Кто вызывает: quote/graph_split.rs. От чего зависит: quote/{route_calc, graph_seq, pool_tax, split_grid}.rs.

use rust_decimal::Decimal;

use crate::core::types::{Side, TokenTaxes};
use crate::venues::bsc_dex::ctx::Ctx;
use crate::venues::bsc_dex::quote::path::Path;
use crate::venues::bsc_dex::quote::{self, graph_seq, pool_tax, route_calc};

use super::{Cand, grid};

/// Новые пути затронутых долей (индекс кандидата, путь) и прирост их USDT.
pub(super) type Grown = (Vec<(usize, Path)>, Decimal);

/// Последний шаг продажи доводит долю `i` до `all` монет. Дробь меньше единицы токена должна помещаться в пулы и с
/// округлением вверх, иначе глубины не хватает: возвращает долю, урезанную до целых единиц, и её пути. None — помещается.
/// Ошибок нет.
pub(super) fn short(
    ctx: &Ctx,
    cands: &[Cand],
    i: usize,
    all: Decimal,
    t: &TokenTaxes,
) -> Option<(Decimal, Grown)> {
    let dec = cands[i].legs.first()?.dec_in;
    let to = |x: Decimal| try_step(ctx, cands, i, x - cands[i].qty, Side::Sell, t);
    if to(grid::up(all, dec)?).is_some() {
        return None;
    }
    let cut = grid::down(all, dec)?;
    Some((cut, to(cut)?))
}

/// Шаг пути `i`: новые пути затронутых долей и прирост их USDT (решение 223: общий пул с открытой долей — совместно,
/// иначе — путь один). Только чтение кандидатов — можно считать параллельно (решение 336). None — путь шаг не принял.
/// Ошибок нет.
pub(super) fn try_step(
    ctx: &Ctx,
    cands: &[Cand],
    i: usize,
    step: Decimal,
    side: Side,
    t: &TokenTaxes,
) -> Option<Grown> {
    if partners(cands, i) {
        return joint(ctx, cands, i, step, side, t);
    }
    let c = &cands[i];
    let tax_keep = pool_tax::coin_keep(&c.legs, side, t);
    let p = route_calc::eval(ctx, &c.legs, side, c.qty + step, tax_keep).ok()?;
    let before = c.got.as_ref().map_or(Decimal::ZERO, |g| g.usdt);
    let d = p.usdt - before;
    Some((vec![(i, p)], d))
}

/// Есть ли у пути `i` общий пул с другой открытой долей (решение 223). Ошибок нет.
fn partners(cands: &[Cand], i: usize) -> bool {
    let mine = &cands[i].legs;
    cands.iter().enumerate().any(|(j, c)| {
        j != i
            && c.got.is_some()
            && c.legs.iter().any(|a| {
                // Решение 295: по физическому пулу (site) — пары одного многомонетного пула тоже «общий пул».
                mine.iter().any(|b| {
                    a.entry.shares_liquidity(&b.entry)
                        || quote::bundles_route::shares(a, b)
                        || quote::temple_budget::shared(a, b)
                        || quote::bancor_sequence::withdrawal(a)
                            .is_some_and(|v| quote::bancor_sequence::withdrawal(b) == Some(v))
                })
            })
    })
}

/// Совместная оценка шага пути `i` (решение 223): открытые доли и путь `i` (его количество + шаг) — по порядку
/// кандидатов (= порядок исполнения долей) на последовательных состояниях общих пулов (quote/graph_seq.rs).
/// Возвращает: новые пути этих долей и прирост суммы их USDT против текущих путей открытых долей; None — не считается
/// (общий пул вида без расчёта состояния после обмена — вторая доля через него не открывается; доля не исполнима на
/// сдвинутом пуле). Ошибок иных нет.
fn joint(
    ctx: &Ctx,
    cands: &[Cand],
    i: usize,
    step: Decimal,
    side: Side,
    t: &TokenTaxes,
) -> Option<Grown> {
    let idx: Vec<usize> = (0..cands.len())
        .filter(|&j| j == i || cands[j].got.is_some())
        .collect();
    let shares: Vec<(&[route_calc::Leg], Decimal)> = idx
        .iter()
        .map(|&j| {
            let add = if j == i { step } else { Decimal::ZERO };
            (cands[j].legs.as_slice(), cands[j].qty + add)
        })
        .collect();
    let paths = graph_seq::eval(ctx, &shares, side, t).ok()?;
    let now: Decimal = cands
        .iter()
        .filter_map(|c| c.got.as_ref())
        .map(|g| g.usdt)
        .sum();
    let next: Decimal = paths.iter().map(|p| p.usdt).sum();
    Some((idx.into_iter().zip(paths).collect(), next - now))
}
