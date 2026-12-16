//! Файл: venues/bsc_dex/check/v2_fee_proof.rs
//! Что делает: решение 560 — чистая математика доказательства комиссии простой пары V2 по ответам роутера своей DEX
//! (Router.getAmountsOut). Точка — вход x, ответ роутера o и резервы входа / выхода пары из того же пакета на том же
//! блоке. Формула пары V2 с делением вниз: o = ⌊x·k·Rout / (Rin·1e6 + x·k)⌋, где k = 1 000 000 − комиссия в долях 1e-6
//! («остаётся после комиссии»). Формула растёт с k, поэтому точке подходит отрезок k (interval); отрезки пересекаются
//! внутри стороны и между сторонами (prove). Комиссия доказана, только когда общий отрезок — одно число и формула бота
//! (math/v2.rs: та же дробь, что в горячем пути quote/pool_quote.rs) с этой комиссией даёт ответ роутера на каждой
//! точке до единицы (holds). Иначе — причина «не доказано» своими словами. Соседние комиссии не перебираются:
//! единственность следует из равенства границ. Вся арифметика — checked_* над U256, переполнение — «не доказано».
//! Кто вызывает: check/quoter_fee_batch.rs; тесты (tests/v2_fee_router_560; арифметика — v2_fee_proof_tests.rs).
//! От чего зависит: math/v2.rs (fee_ratio, amount_out), alloy-primitives, rust_decimal.
//! Настройки: нет.
//!
//! getAmountOut / getAmountsOut — UniswapV2Library.sol (ссылка — шапка math/v2.rs).

use alloy_primitives::U256;
use rust_decimal::Decimal;

use super::super::math::v2;

/// Шкала комиссии: доли 1e-6 — единица Pool.fee_pips и шага V2 исполнителя (contracts/ArbExecutor.sol, feePips).
pub const SCALE: u32 = 1_000_000;

/// Точка доказательства: вход, ответ роутера, резерв входа и резерв выхода пары (минимальные единицы токенов).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: U256,
    pub o: U256,
    pub r_in: U256,
    pub r_out: U256,
}

/// ⌈a / b⌉. None — b = 0 или числа не помещаются.
fn ceil_div(a: U256, b: U256) -> Option<U256> {
    let q = a.checked_div(b)?;
    if a.checked_rem(b)?.is_zero() {
        Some(q)
    } else {
        q.checked_add(U256::from(1u8))
    }
}

/// Отрезок k (от 1 до 1e6), при котором формула пары V2 даёт ровно ответ роутера точки: нижняя граница —
/// ⌈1e6·o·Rin / (x·(Rout − o))⌉, верхняя — ⌈1e6·(o + 1)·Rin / (x·(Rout − o − 1))⌉ − 1 (при Rout − o − 1 = 0 — 1e6).
/// Принимает: точку. Возвращает: (нижняя, верхняя); нижняя больше верхней — точке не подходит ни одна комиссия.
/// None — точка негодна (x = 0, Rin = 0, o = 0 или o ≥ Rout) или числа не помещаются.
pub fn interval(p: &Point) -> Option<(U256, U256)> {
    let (one, scale) = (U256::from(1u8), U256::from(SCALE));
    if p.x.is_zero() || p.r_in.is_zero() || p.o.is_zero() || p.o >= p.r_out {
        return None;
    }
    let rest = p.r_out.checked_sub(p.o)?;
    let low = scale.checked_mul(p.o)?.checked_mul(p.r_in)?;
    let lo = ceil_div(low, p.x.checked_mul(rest)?)?;
    let tail = rest.checked_sub(one)?;
    let hi = if tail.is_zero() {
        scale
    } else {
        let high = scale
            .checked_mul(p.o.checked_add(one)?)?
            .checked_mul(p.r_in)?;
        ceil_div(high, p.x.checked_mul(tail)?)?.checked_sub(one)?
    };
    Some((lo.max(one), hi.min(scale)))
}

/// Общий отрезок k точек одной стороны в границах шкалы. Принимает: точки, имя стороны для причины. Ошибки (текст):
/// нет точек или точка вне формулы; отрезки точек не пересекаются — формула не воспроизводит ответы роутера.
fn side(points: &[Point], name: &str) -> Result<(u32, u32), String> {
    let mut all: Option<(U256, U256)> = None;
    for p in points {
        let Some((lo, hi)) = interval(p) else {
            return Err(outside(name));
        };
        all = Some(all.map_or((lo, hi), |(a, b)| (a.max(lo), b.min(hi))));
    }
    let Some((lo, hi)) = all else {
        return Err(outside(name));
    };
    match (u32::try_from(lo), u32::try_from(hi)) {
        (Ok(a), Ok(b)) if a <= b => Ok((a, b)),
        _ => Err(format!(
            "формула пары V2 не воспроизводит ответы роутера ({name})"
        )),
    }
}

/// Причина: точка стороны вне формулы пары V2. Ошибок нет.
fn outside(name: &str) -> String {
    format!(
        "точка вне формулы пары V2: нет входа или резерва, ответ роутера 0 или не меньше резерва выхода, либо числа \
         не помещаются ({name})"
    )
}

/// Причина: стороны по отдельности сходятся, вместе — нет. Принимает: границы k покупки и продажи. Ошибок нет.
pub fn split(buy: (u32, u32), sell: (u32, u32)) -> String {
    let fee = |k: u32| SCALE.saturating_sub(k);
    format!(
        "комиссия разная по сторонам: покупка {}…{}, продажа {}…{} из 1e6",
        fee(buy.1),
        fee(buy.0),
        fee(sell.1),
        fee(sell.0)
    )
}

/// Причина: общий отрезок шире одного числа. Принимает: наименьшую и наибольшую подходящую комиссию. Ошибок нет.
pub fn many(from: u32, to: u32) -> String {
    format!("подходит несколько комиссий: от {from} до {to} из 1e6 — суммы малы")
}

/// Причина: расчёт бота с найденной комиссией не дал ответ роутера. Принимает: комиссию (доли 1e-6). Ошибок нет.
pub fn differs(fee: u32) -> String {
    format!("расчёт бота с комиссией {fee} из 1e6 не равен ответу роутера")
}

/// Формула бота (math/v2.rs amount_out с дробью fee_ratio) с комиссией `fee` даёт ответ роутера на каждой точке до
/// единицы. Принимает: комиссию (доли 1e-6), точки. Возвращает: да / нет (дробь не строится — нет). Ошибок нет.
pub fn holds(fee: u32, points: &[Point]) -> bool {
    let pct = Decimal::from(fee) / Decimal::from(10_000u32);
    let Some(ratio) = v2::fee_ratio(pct) else {
        return false;
    };
    points
        .iter()
        .all(|p| v2::amount_out(p.x, p.r_in, p.r_out, ratio) == Some(p.o))
}

/// Доказательство комиссии по точкам двух сторон (см. шапку). Принимает: точки покупки и точки продажи. Возвращает:
/// комиссию в долях 1e-6. Ошибки (текст причины «не доказано»): точка вне формулы, формула не воспроизводит ответы
/// стороны, комиссия разная по сторонам, подходит несколько комиссий, формула бота ответ роутера не дала.
pub fn prove(buy: &[Point], sell: &[Point]) -> Result<u32, String> {
    let (b, s) = (side(buy, "покупка")?, side(sell, "продажа")?);
    let (lo, hi) = (b.0.max(s.0), b.1.min(s.1));
    if lo > hi {
        return Err(split(b, s));
    }
    if lo < hi {
        return Err(many(SCALE.saturating_sub(hi), SCALE.saturating_sub(lo)));
    }
    let fee = SCALE.saturating_sub(lo);
    if !holds(fee, buy) || !holds(fee, sell) {
        return Err(differs(fee));
    }
    Ok(fee)
}

#[cfg(test)]
#[path = "v2_fee_proof_tests.rs"]
mod tests;
