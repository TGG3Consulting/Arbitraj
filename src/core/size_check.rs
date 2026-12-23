//! Файл: core/size_check.rs
//! Что делает: решение 602 (t159 рев.1) — закрытие отрезка обычного подбора верхом прибыли на свежем снимке рынка (cover;
//! общее для добора до ответа и сверки) и фоновая сверка отвеченного кандидата (background): после ответа, своей
//! задачей, по одному кандидату; прежний объём пересчитывается на снимке, каждая точка сверяется с верхом, итог — в
//! счётчики (size_bound_rec.rs). Решений не меняет.
//! Кто вызывает: core/size_topup.rs (cover), core/size_seed.rs (background).
//! От чего зависит: core/{size_seed, size_market, size_cover, size_mode, size_bound_rec, dirctx}.rs.
//! Настройки: size.bound_gap_usd, size.bound_extra_evals (через Rule).

use rust_decimal::Decimal;
use tokio::sync::Semaphore;

use crate::core::types::Direction;

use super::dirctx::DirCtx;
use super::engine::Core;
use super::size_bound_rec as rec;
use super::size_cover::{Cover, Goal, Run};
use super::size_market::{Built, Market, Na, build};
use super::size_mode::Rule;
use super::size_seed::Seed;

/// Фоновая сверка — по одному кандидату: нагрузка ограничена.
static ONE: Semaphore = Semaphore::const_new(1);

/// Закрытие отрезка подбора на свежем снимке. Принимает: ядро, направление, итог подбора, (g, N), уступать ли места
/// (true — добор до ответа; false — фоновая сверка, прежний объём считается всегда). Ошибки: Na.
pub(super) async fn cover(
    core: &Core,
    d: &Direction,
    seed: &Seed,
    (gap, extra): (Decimal, u32),
    polite: bool,
) -> Result<(DirCtx, Built, Cover), Na> {
    let (lo, hi, n) = seed.range.ok_or_else(|| {
        (
            "settlement_units",
            "сетка объёмов не равномерная".to_string(),
        )
    })?;
    let cx = DirCtx::build(core, d).map_err(|e| ("no_data", e))?;
    let mut b = build(core, &cx).await?;
    if !polite {
        rec::sieve_more(&b.up, seed.min);
    }
    let mut m = Market {
        core,
        cx: &cx,
        frozen: &b.frozen,
        budget: seed.budget,
        dex: b.dex.as_ref().map(|x| x.0),
        gas_price: b.gas_price,
        tol: gap / Decimal::TEN,
        polite,
    };
    let goal = Goal {
        min_usd: seed.min.0,
        min_pct: seed.min.1,
        gap,
        extra,
    };
    let c = Run::new(&mut m, &mut b.up, seed.step, goal)
        .cover((lo, hi), Some(n), !polite)
        .await;
    Ok((cx, b, c))
}

/// Что делает: фоновая сверка отвеченного кандидата (см. шапку). Принимает: ядро, направление, режим, итог подбора.
/// Ошибок нет.
pub async fn background(core: &Core, d: &Direction, rule: Rule, seed: Seed) {
    let Ok(_one) = ONE.try_acquire() else {
        return rec::bump_plain("skip_busy");
    };
    if rec::excluded(d) {
        return rec::bump_plain("skip_excluded");
    }
    // Без g и N — только сверка прежнего объёма с верхом.
    let limits = rule.topup().unwrap_or((Decimal::ZERO, 1));
    match Box::pin(cover(core, d, &seed, limits, false)).await {
        Err((class, _)) => rec::bump_plain(&format!("na_{class}")),
        Ok((cx, b, c)) => {
            rec::note(core, &cx, &b, &c, (limits.0, seed.early)).await;
            if let Some(x) = c.broken {
                rec::broken(core, &cx, &b, x);
            }
        }
    }
}
