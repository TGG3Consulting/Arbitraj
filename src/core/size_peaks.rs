//! Файл: core/size_peaks.rs
//! Что делает: уточнение всех локальных максимумов прибыли среди посчитанных точек (решение 66, п. 3 size_search.rs;
//! решение 336 — при параллельных точках все пики в ногу). Вынесено из size_search.rs без изменений логики (решение
//! 601: файл перерос 200 строк).
//! Кто вызывает: core/size_search.rs (не при раннем выходе 337).
//! От чего зависит: core/size_memo.rs, core/size_refine.rs, core/size_par.rs, core/calc_detail.rs.
//! Настройки: size.refine_steps, size.tolerance_pct (через Params).

use rust_decimal::Decimal;

use super::calc_detail::stage_detail;
use super::size::{Curve, Fail, Params};
use super::size_memo::Memo;
use super::size_par::refine_all;
use super::size_refine::refine;
use super::size_search::REFINE;

/// Что делает: уточнение пиков (см. шапку). Принимает: расчёты, параметры, допустимые точки по возрастанию объёма,
/// ширину остановки. Возвращает: сколько пиков уточнялось. Ошибки: Stop.
pub async fn peaks<C: Curve>(
    m: &mut Memo<'_, C>,
    p: &Params,
    ok: &[(u64, Decimal)],
    tol: u64,
) -> Result<u32, Fail> {
    let mut peaks = 0u32;
    // Решение 336: параллельные точки — все пики уточняются в ногу (те же точки, что по очереди).
    let par = m.par() > 1;
    let mut spans: Vec<(u64, u64)> = Vec::new();
    for i in 0..ok.len() {
        let left_ok = i == 0 || ok[i].1 >= ok[i - 1].1;
        let right_ok = i + 1 == ok.len() || ok[i].1 >= ok[i + 1].1;
        if !(left_ok && right_ok) || m.capped() {
            continue;
        }
        peaks += 1;
        let a = if i == 0 { ok[i].0 } else { ok[i - 1].0 };
        let b = if i + 1 == ok.len() {
            ok[i].0
        } else {
            ok[i + 1].0
        };
        if par {
            spans.push((a, b));
            continue;
        }
        Box::pin(stage_detail(
            || REFINE.into(),
            refine(m, a, b, p.refine_steps, tol),
        ))
        .await?;
    }
    if !spans.is_empty() {
        Box::pin(stage_detail(
            || REFINE.into(),
            refine_all(m, &spans, p.refine_steps, tol),
        ))
        .await?;
    }
    Ok(peaks)
}
