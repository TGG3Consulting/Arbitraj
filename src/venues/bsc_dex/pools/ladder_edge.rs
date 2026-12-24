//! Файл: venues/bsc_dex/pools/ladder_edge.rs
//! Что делает: решение 620 (К19) — край «лесенки цен пула» из ответов самого пула (Metric OMM, iZiSwap, Biswap V3).
//! 1. point — ступень, которую пул взял не целиком, раньше обрывала лесенку на прошлой ступени: глубина между ними
//!    терялась (iziswap-base ETH: ступени 2000 и 5000 USDC, пул берёт 2759). Но сам ответ уже называет край: сколько пул
//!    взял и сколько отдал — это точный ответ на вход «сколько взял» (проверено на семи пулах, запись
//!    tests/data/ladder_edge_620). Он и становится последней точкой; запросов для этого нет. Только при заданной
//!    dex.pmm_ladder_refine_points: у края кривая круче всего, отрезок до него проверяет ladder_refine.rs в том же
//!    пределе, непроверенное отбрасывается (tail);
//! 2. known — чтение ПЕРЕД СДЕЛКОЙ (pools/order_read.rs, Order): спрашиваются сразу обе стороны на входах фоновой лесенки
//!    этого пула — без прохода по ступеням, второй пачки и кругов уплотнения. Точки — ответы пула на блоке сделки.
//!    Фоновой лесенки нет — прежний путь.
//!
//! Кто вызывает: pools/load_metric_ladder.rs (read_with).
//! От чего зависит: load_metric_ladder.rs (Answer, Quoter, ask), order_read.rs (background), registry.rs, core/types.
//! Настройки: через вызывающего (dex.pmm_ladder_refine_points).

use alloy_primitives::{Address, U256};
use serde_json::Value;

use crate::core::types::{LadderPoint, PoolRef, PoolState};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::load_metric_ladder::{Answer, Quoter, ask};
use super::order_read;
use super::registry::Registry;

/// Лесенка пула: котируемая → монета и монета → котируемая.
pub(super) type Sides = (Vec<LadderPoint>, Vec<LadderPoint>);

/// Точки прохода из ответов по порядку сумм: до первого края, нуля или невозрастающей суммы. `edge` — добавить точку края
/// (point). Ошибок нет.
pub(super) fn points(amounts: &[U256], answers: Vec<Answer>, edge: bool) -> Vec<LadderPoint> {
    let mut out: Vec<LadderPoint> = Vec::new();
    for (a, ans) in amounts.iter().zip(answers) {
        match ans {
            Answer::Full(o) => {
                if a.is_zero() || out.last().is_some_and(|p| p.amount_in >= *a) {
                    break;
                }
                out.push(LadderPoint { amount_in: *a, amount_out: o });
            }
            Answer::Edge(cut) => {
                out.extend(point(&out, cut).filter(|_| edge));
                break;
            }
        }
    }
    out
}

/// Точка края: пул взял `used` из ступени и отдал `out`. None — ответ без чисел (откат), точек ещё нет (пустое
/// направление — как раньше) или край не дальше последней точки. Ошибок нет.
fn point(pts: &[LadderPoint], cut: Option<(U256, U256)>) -> Option<LadderPoint> {
    let (last, (amount_in, amount_out)) = (pts.last()?, cut?);
    (amount_in > last.amount_in && amount_out > last.amount_out).then_some(LadderPoint { amount_in, amount_out })
}

/// Вход последней ступени, если за ней стоит точка края (её вход — не ступень). None — края нет. Ошибок нет.
pub(super) fn tail(amounts: &[U256], pts: &[LadderPoint]) -> Option<U256> {
    let [.., step, last] = pts else { return None };
    (!amounts.contains(&last.amount_in)).then_some(step.amount_in)
}

/// Обе стороны перед сделкой на входах фоновой лесенки (см. шапку). Принимает: окружение, реестр, пул, zeroForOne сторон
/// (вход — котируемая, вход — монета), тег блока, квотер. Возвращает: стороны; None — чтение не перед сделкой или
/// фоновой лесенки нет. Ошибки: как у load_metric_ladder.rs ask.
pub(super) async fn known(
    ctx: &Ctx,
    reg: &Registry,
    pool: Address,
    (zq, zc): (bool, bool),
    tag: &Value,
    q: Quoter,
) -> GatewayResult<Option<Sides>> {
    let Some(e) = order_read::background(reg, &PoolRef::Contract(pool)) else {
        return Ok(None);
    };
    let PoolState::OraclePmm(d) = &e.pool.state else {
        return Ok(None);
    };
    if d.ladder_quote_in.is_empty() {
        return Ok(None);
    }
    let sums = |l: &[LadderPoint]| l.iter().map(|p| p.amount_in).collect::<Vec<U256>>();
    let (a, b) = (sums(&d.ladder_quote_in), sums(&d.ladder_base_in));
    let (x, y) = tokio::try_join!(ask(ctx, pool, zq, &a, tag, q, false), ask(ctx, pool, zc, &b, tag, q, false))?;
    Ok(Some((points(&a, x, true), points(&b, y, true))))
}

#[cfg(test)]
#[path = "ladder_edge_tests.rs"]
mod tests;
