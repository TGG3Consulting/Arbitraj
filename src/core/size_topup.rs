//! Файл: core/size_topup.rs
//! Что делает: решение 602 (t159 рев.1 с правками Р1–Р3 критики) — верх прибыли после обычного подбора:
//! - decide — расчёт кандидата как раньше (profit.rs); принят — ответ сразу, без единой новой операции. Отказ после
//!   финальной котировки при size.bound_mode = search — добор: на снимке рынка доказать, что проходящего объёма нет, или
//!   найти его (size_cover.rs, не больше size.bound_extra_evals расчётов). Найденный проходит живую финальную котировку
//!   и оба порога — тогда принят; иначе остаётся прежний отказ с пояснением;
//! - срок добора свой: остаток profit.calc_timeout_ms минус время прежней финальной (на вторую); прежний подбор его не
//!   видит. Срок не задан — добора нет. Место нужно новому кандидату — добор кончается (cand_wait.rs room).
//!   Сверка после ответа, фоном, — size_check.rs. Сверок на эти виды пулов мало или было нарушение — добора нет
//!   (size_ready.rs), причина — в тексте отказа.
//!
//! Кто вызывает: core/candidates.rs (decide).
//! От чего зависит: core/{profit, size_seed, size_check, size_cover, size_mode, size_live, size_ready, size_bound_rec}.rs.
//! Настройки: size.bound_mode, size.bound_gap_usd, size.bound_extra_evals, profit.calc_timeout_ms.

use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::Direction;
use crate::settings::read::At;

use super::costs::Calc;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::profit::Verdict;
use super::size_bound_rec as rec;
use super::size_check::{NOT_READY, cover};
use super::size_cover::Cover;
use super::size_curve::size_source::WithMemory;
use super::size_market::Na;
use super::size_mode::{Mode, Rule};
use super::size_seed::take;

/// Что делает: расчёт кандидата с добором при отказе (см. шапку). Принимает: как profit.rs decide_capped от очереди
/// кандидатов. Возвращает: Verdict. Ошибок нет.
pub async fn decide(
    core: &Core,
    d: &Direction,
    mode: &super::dry::Mode,
    pre: Option<Box<DirCtx>>,
    from: Instant,
) -> Verdict {
    // Решение 642: котировки точек подбора — с памятью; финальная котировка внутри — обычная.
    let v = super::profit::decide_from::<WithMemory>(core, d, mode, None, None, pre, Some(from));
    let v = Box::pin(v).await;
    super::size_seed::answered(matches!(v, Verdict::Accept(_)));
    let (reason, best) = match v {
        Verdict::Reject { reason, best } => (reason, best),
        v => return v,
    };
    let rule = super::size_mode::rule(&core.inner.deps.settings);
    let Some(rule) = rule.filter(|r| r.mode == Mode::Search && best.is_some()) else {
        return Verdict::Reject { reason, best };
    };
    let note = match Box::pin(rescue(core, d, rule, from)).await {
        Ok(Ok(c)) => {
            super::size_seed::answered(true);
            return Verdict::Accept(*c);
        }
        Ok(Err(note)) => note,
        Err((class, why)) => format!("верх не действует ({class}): {why}"),
    };
    Verdict::Reject {
        reason: format!("{reason}; {note}"),
        best,
    }
}

/// Добор после отказа. Возвращает: расчёт, прошедший живую финальную котировку, или пояснение отказа. Ошибки: Na.
async fn rescue(
    core: &Core,
    d: &Direction,
    rule: Rule,
    from: Instant,
) -> Result<Result<Box<Calc>, String>, Na> {
    let s = &core.inner.deps.settings;
    let unset = |n: &str| ("unset", format!("не задана {n}"));
    // Допуск search — по записи (size_ready.rs); только память. Не допущен — как record, причина — в отказе.
    let (way, kinds) = super::size_live::ways(core, d).await?;
    if let Some(why) = super::size_ready::lack(&rule, way, &kinds) {
        return Err((NOT_READY, why));
    }
    let (gap, extra) = rule.topup().ok_or_else(|| unset(&rule.missing()))?;
    let total = s
        .integer("profit.calc_timeout_ms", At::default())
        .ok()
        .filter(|ms| *ms > 0);
    let total = Duration::from_millis(total.ok_or_else(|| unset("profit.calc_timeout_ms"))?);
    let seed = take().ok_or_else(|| ("no_data", "подбор не дошёл до конца".to_string()))?;
    if seed.early {
        return Err(("early", "ранний выход подбора 337".into()));
    }
    if rec::excluded(d) {
        return Err((
            "excluded",
            "направление исключено: на нём верх уже ошибся".into(),
        ));
    }
    // Время прежней финальной котировки оставляем на вторую (Р3).
    let end = from
        .checked_add(total)
        .and_then(|t| t.checked_sub(seed.at.elapsed()))
        .filter(|t| *t > Instant::now());
    let end = end.ok_or_else(|| ("late", "остатка срока расчёта на добор нет".to_string()))?;
    let work = Box::pin(cover(core, d, &seed, &rule, (gap, extra), true));
    let Ok(done) = tokio::time::timeout_at(end.into(), work).await else {
        rec::bump_plain("rescue_late");
        return Ok(Err(
            "верх: срок расчёта вышел раньше, чем отрезок закрылся".into()
        ));
    };
    let (cx, b, c) = done?;
    if let Some(x) = c.broken {
        rec::broken(core, &cx, &b, x);
    }
    let Some((n, _)) = c.star else {
        rec::bump_plain(if c.stop.is_none() {
            "rescue_proved"
        } else {
            "rescue_open"
        });
        return Ok(Err(note(&c)));
    };
    // Проходящий на снимке — решает живая финальная котировка (как у обычного подбора), докупка не началась.
    let q = Decimal::from(n) * seed.step;
    if !super::ride_quote::idle(core, d) {
        return Err(("ride", "началась докупка монеты".into()));
    }
    let fin = super::profit::final_calc(core, &cx, q, seed.budget, seed.step);
    let mut f = match Box::pin(fin).await {
        Ok(f) => f,
        Err(e) => {
            return Ok(Err(format!(
                "верх: объём {} найден, финальная котировка: {e}",
                q.normalize()
            )));
        }
    };
    if f.profit_usd < seed.min.0 || f.profit_pct < seed.min.1 {
        rec::bump_plain("rescue_lost");
        let (q, p) = (q.normalize(), f.profit_usd.round_dp(4));
        return Ok(Err(format!(
            "верх: объём {q} найден, но финальная котировка порогов не прошла ({p})"
        )));
    }
    rec::bump_plain("rescue_found");
    let mut ch = seed.choice;
    ch.why = format!(
        "{}; добор верха: прежний объём {} не прошёл, взят {}",
        ch.why,
        ch.qty.normalize(),
        f.qty.normalize()
    );
    (ch.qty, ch.profit) = (f.qty, f.profit_usd);
    f.size = Some(ch);
    super::cash_route::noted(&cx, &mut f);
    Ok(Ok(Box::new(f)))
}

/// Пояснение отказа. Ошибок нет.
fn note(c: &Cover) -> String {
    match &c.stop {
        None => format!(
            "верх: проходящего объёма на снимке нет — доказано (расчётов {})",
            c.evals
        ),
        Some(why) => {
            let left = c.left.round_dp(4).normalize();
            format!(
                "верх: остаток до {left} выше порога, расчётов {} ({why})",
                c.evals
            )
        }
    }
}
