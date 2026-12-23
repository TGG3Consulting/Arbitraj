//! Файл: core/size_check.rs
//! Что делает: решение 602 (t159 рев.1) — закрытие отрезка обычного подбора верхом прибыли на свежем снимке рынка (cover;
//! общее для добора до ответа и сверки) и фоновая сверка отвеченного кандидата (background): после ответа, своей
//! задачей, по одному кандидату; прежний объём, концы отрезка, соседи и середины пересчитываются на снимке, каждая точка
//! сверяется с верхом (с касательной в ней самой), прошедший пороги — ещё с живым отсевом (size_live.rs); итог — в
//! счётчики (size_bound_note.rs, size_bound_rec.rs). Решений не меняет.
//! Кто вызывает: core/size_topup.rs (cover), core/size_seed.rs (background).
//! От чего зависит: core/{size_seed, size_market, size_cover, size_live, size_ready, size_mode, size_bound_rec, dirctx}.rs.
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

/// Закрытие отрезка подбора на свежем снимке. Принимает: ядро, направление, итог подбора, режим, (g, N), до ответа ли
/// (true — добор: уступать место; false — фоновая сверка: прежний объём считается всегда, ещё точки сверки и живой
/// отсев). Ошибки: Na.
pub(super) async fn cover(
    core: &Core,
    d: &Direction,
    seed: &Seed,
    rule: &Rule,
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
    let was = if polite {
        Err(("polite", String::new()))
    } else {
        super::size_live::before(core, &cx).await
    };
    let mut b = build(core, &cx).await?;
    let way = rec::way(b.dex.as_ref().map(|x| x.0));
    if polite && let Some(why) = super::size_ready::lack(rule, way, &b.kinds) {
        return Err((NOT_READY, why));
    }
    let steps = if polite {
        vec![]
    } else {
        rec::sieve_more(&b.up, seed.min);
        audit_steps(lo, hi, n)
    };
    let mut m = Market {
        core,
        cx: &cx,
        frozen: &b.frozen,
        budget: seed.budget,
        dex: b.dex.as_ref().map(|x| x.0),
        pools: &b.pools,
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
        .cover((lo, hi), Some(n), &steps)
        .await;
    // Живой отсев против объёма, прошедшего пороги на снимке (только после ответа).
    if !polite
        && c.star.is_some()
        && let Some(why) = super::size_live::check(core, &cx, &b, &was, seed.min).await
    {
        rec::wrong_cut(core, &cx, &b, &c, &why);
    }
    Ok((cx, b, c))
}

/// Класс «search не действует» (size_ready.rs).
pub(super) const NOT_READY: &str = "not_ready";

/// Шаги сверки сверх добора: концы отрезка, соседи найденного, середины. Ошибок нет.
pub fn audit_steps(lo: u64, hi: u64, n: u64) -> Vec<u64> {
    let mid = |a: u64, b: u64| a.min(b) + a.abs_diff(b) / 2;
    vec![
        lo,
        hi,
        n.saturating_sub(1),
        n.saturating_add(1),
        mid(lo, n),
        mid(n, hi),
    ]
}

/// Что делает: фоновая сверка отвеченного кандидата (см. шапку). Принимает: ядро, направление, режим, итог подбора.
/// Ошибок нет.
pub async fn background(core: &Core, d: &Direction, rule: Rule, seed: Seed) {
    // Без g и N сверять нечем: «тесно» не определено — отказ с именами настроек, а не допуск 0.
    let Some(limits) = rule.topup() else {
        return rec::bump_plain(&format!("na_unset: {}", rule.missing()));
    };
    let Ok(_one) = ONE.try_acquire() else {
        return rec::bump_plain("skip_busy");
    };
    if rec::excluded(d) {
        return rec::bump_plain("skip_excluded");
    }
    match Box::pin(cover(core, d, &seed, &rule, limits, false)).await {
        Err((class, _)) => rec::bump_plain(&format!("na_{class}")),
        Ok((cx, b, c)) => {
            super::size_bound_note::note(core, &cx, &b, &c, (limits.0, seed.early)).await;
            if let Some(x) = c.broken {
                rec::broken(core, &cx, &b, x);
            }
        }
    }
}
