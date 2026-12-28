//! Файл: venues/bsc_dex/quote/select_static.rs
//! Что делает: решение 583 (часть F, суд Н8) — СТАТИЧЕСКИЙ допуск пула, общий для котировки (quote/select.rs
//! usable_with) и отбора кругов DEX ↔ DEX (quote/cycle_grade.rs): то, что не зависит от суммы, глубины и плановой цены газа.
//! select.rs зовёт части на прежних местах, поэтому порядок проверок и тексты причин прежние:
//! - head — недостоверный пул, пустой пул (quote/emptiness.rs); после него в select — предел газа Solidly (q.plan_gas);
//! - sleep — пул спит (select::ASLEEP); после него в select — мелкая сторона;
//! - tail — DEX подключена и вид не менялся (families::still, в т. ч. dex.pool_enabled), Infinity Stable с крючком
//!   из dex.stable_hooks, ручной запрет пула (banned), допуск и влияние крючка (перенесено из select.rs без изменений).
//!
//! Отбор кругов зовёт те же head, sleep, tail: круг со стороной, которую select отверг бы этими причинами, в отбор не
//! идёт (раньше такие круги занимали верх N, как Elastic).
//! Кто вызывает: quote/select.rs, quote/cycle_grade.rs.
//! От чего зависит: quote/emptiness.rs, pools/families.rs (still), pools/verify_inf_stable.rs, ctx.rs (index.banned),
//! check/state.rs (PoolFacts.hook), check/hooks_probe.rs (SHORT), quote/hook_curve.rs.
//! Настройки: dex.kind, dex.pool_enabled и адреса [DEX] (families::still), dex.stable_hooks [DEX Infinity Stable],
//! hooks.allowed_groups, hooks.max_impact_b_pct, hooks.max_impact_c_pct.

use rust_decimal::Decimal;

use crate::core::types::{CheckState, HookGroup, Side};
use crate::settings::read::At;

use super::super::check::state::PoolFacts;
use super::super::ctx::Ctx;
use super::super::pools::families::{self, Proto};
use super::super::pools::registry::Entry;
use super::super::pools::verify_inf_stable;
use super::pool_role::Role;
use super::hook_curve::HookCurve;

/// Первая часть: пул достоверен и не пуст. Принимает: окружение, запись. Возвращает: Err — причина (тексты как в select.rs).
/// Ошибок иных нет.
pub fn head(ctx: &Ctx, e: &Entry) -> Result<(), String> {
    if !e.valid {
        return Err("данные пула недостоверны (обрыв или перечитывание)".into());
    }
    // Пустой пул — по живому состоянию, не дожидаясь сверки с квотером (quote/emptiness.rs).
    // Раньше — своя причина: «цена оракула устарела» (решение 585 ч. 4, Р1), лесенка не задана (quote/ladder_only.rs).
    if let Some(why) = super::super::pools::oracle_fresh::why(e).or_else(|| super::ladder_only::unset(ctx, e)) {
        return Err(why);
    }
    if super::emptiness::empty(e) {
        return Err(super::emptiness::EMPTY.into());
    }
    Ok(())
}

/// Пул не спит (при ws слушается только добавление ликвидности — состояние может быть старым). Принимает: запись.
/// Возвращает: Err(select::ASLEEP). Ошибок иных нет.
pub fn sleep(e: &Entry) -> Result<(), String> {
    if e.asleep {
        return Err(super::select::ASLEEP.into());
    }
    Ok(())
}

/// Последняя статическая часть: DEX, Infinity Stable, banned, крючок (порядок select.rs). Принимает: окружение, запись,
/// факты пула, сторону, роль в сделке. Возвращает: влияние крючка (наибольшее по лесенке, %, и лесенка) или Err — причина. Ошибок иных нет.
pub fn tail(
    ctx: &Ctx,
    e: &Entry,
    facts: &PoolFacts,
    side: Side,
    role: Role,
) -> Result<(Decimal, HookCurve), String> {
    // DEX подключена и её вид не менялся на лету (pools/families.rs); пул не исключён проверкой «кто меняет».
    families::still(ctx, e.family)?;
    // Решение «122 (Infinity Stable, ответы)»: пул Infinity CL с крючком из dex.stable_hooks — это пул Infinity Stable
    // (одна математика на пул), видом CL в котировку не идёт (например, взят до того, как крючок внесли в список).
    if e.family.proto == Proto::InfinityCl
        && let Some(k) = e.key.as_ref()
        && verify_inf_stable::claimed(ctx, k.hooks())
    {
        return Err(verify_inf_stable::claimed_reason(k.hooks()));
    }
    if let Some(why) = ctx.index.banned(&e.pool.reference) {
        return Err(why.to_string());
    }
    hook(ctx, e, facts, side, role)
}

/// Отказ «крючок ещё не мерили»: не свойство пула — у вселенной такая сторона ждёт замера (cycle_grade.rs, решение 639).
pub const HOOK_NOT_YET: &str = "влияние крючка ещё не измерено";

/// Допуск крючка и его влияние на сторону: (наибольшее по лесенке, %, и лесенка с лимитом — решение «335 (лесенка
/// влияния)»). Err — пул не допущен (причина).
fn hook(
    ctx: &Ctx,
    e: &Entry,
    facts: &PoolFacts,
    side: Side,
    role: Role,
) -> Result<(Decimal, HookCurve), String> {
    // Решение 585 ч. 4 (§3): группа для допуска — pools/hooks.rs effective_group (Alphix с лесенкой квотера — A).
    let Some(group) = super::super::pools::hooks::effective_group(e) else {
        return Ok((Decimal::ZERO, HookCurve::default()));
    };
    if group == HookGroup::A {
        return Ok((Decimal::ZERO, HookCurve::default()));
    }
    let allowed = ctx
        .settings
        .text("hooks.allowed_groups", At::default())
        .map_err(|e| e.message)?;
    let ok = match group {
        HookGroup::A => true,
        HookGroup::B => allowed == "A+B" || allowed == "A+B+C",
        HookGroup::C => allowed == "A+B+C",
    };
    if !ok {
        return Err(format!(
            "крючок группы {group:?} не допущен (hooks.allowed_groups = {allowed})"
        ));
    }
    let limit_name = if group == HookGroup::B {
        "hooks.max_impact_b_pct"
    } else {
        "hooks.max_impact_c_pct"
    };
    // Решение 247, п. В: продажа выхода — порог входа hooks.max_impact_* не применяется (влияние — в модель); решение 750 — и у
    // перевёрнутой записи пула её монеты (pool_role.rs).
    let exit = role.hook_free(side);
    let limit = if exit {
        None
    } else {
        Some(
            ctx.settings
                .decimal(limit_name, At::default())
                .map_err(|e| e.message)?,
        )
    };
    let (impact, steps) = match facts.hook.as_ref().map(|c| &c.impact) {
        // Ревью 3 (Б4, Н-в): сторона «не прошла» (квотер отказал на её наименьшей сумме) — только эта сторона.
        Some(CheckState::Known(i)) => match (side, &i.buy_fail, &i.sell_fail) {
            (Side::Buy, Some(why), _) | (Side::Sell, _, Some(why)) => {
                return Err(format!("проверка крючка на эту сторону не прошла: {why}"));
            }
            (Side::Buy, ..) => (i.buy_pct, &i.buy),
            (Side::Sell, ..) => (i.sell_pct, &i.sell),
        },
        // Не хватает ликвидности на пробу крючка — свойство пула, причина как есть (check/hooks_probe.rs SHORT).
        Some(CheckState::Failed { reason })
            if reason.starts_with(super::super::check::hooks_probe::SHORT) =>
        {
            return Err(reason.clone());
        }
        Some(CheckState::Failed { reason }) => {
            return Err(format!("проверка крючка не прошла: {reason}"));
        }
        _ => return Err(HOOK_NOT_YET.into()),
    };
    // Решение «335 (лесенка влияния)»: лимит — к влиянию на сумме сделки (HookCurve::pct_at); здесь пул отсекается,
    // только если лимит превышен уже на наименьшей сумме (без лесенки — на единственной).
    let least = steps.iter().map(|s| s.pct).min().unwrap_or(impact);
    if let Some(limit) = limit.filter(|l| least > *l) {
        return Err(format!(
            "влияние крючка {least}% больше {limit_name} ({limit}%)"
        ));
    }
    // Ревью Б1 (в): продажа выхода — оценка вне измеренного (open); факт на её сумме — проба перед сделкой
    // (exec/hook_trade.rs), пул для продажи держимых монет не выпадает до следующего цикла крючков.
    // Ревью 4 лесенки (Н1): лесенка — общая (Arc): допуск берёт ссылку, точки не копируются.
    let curve = HookCurve {
        steps: (!steps.is_empty()).then(|| std::sync::Arc::clone(steps)),
        limit: limit.map(|l| (limit_name, l)),
        open: exit,
    };
    Ok((impact.max(Decimal::ZERO), curve))
}
