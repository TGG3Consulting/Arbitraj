//! Файл: core/size_bisect.rs
//! Что делает: ход бисекции границ объёма (решения 66, 336; вынос 644 из size_bounds.rs, порядок проб прежний): top — верх,
//! low — низ. Чем судить объём, решает Judge: полный расчёт (память точек Memo) или проба по правилам без котировки DEX
//! (size_rule_bounds.rs). Ход один, поэтому при одинаковых ответах обе дают одну границу.
//! Кто вызывает: core/size_bounds.rs, core/size_rule_bounds.rs.
//! От чего зависит: core/size.rs, core/size_memo.rs, core/size_par.rs (probes).
//! Настройки: size.bisect_steps, size.bisect_probes (через вызывающих).

use std::future::Future;

use super::size::{Curve, Fail};
use super::size_memo::Memo;
use super::size_par::probes;

/// Что объём значит для бисекции.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Small,
    Fits,
    Large,
}

/// Вид точки. Ошибки: Stop — расчёт невозможен.
pub(super) fn mark_of<T>(r: &Result<T, Fail>) -> Result<Mark, Fail> {
    match r {
        Ok(_) => Ok(Mark::Fits),
        Err(Fail::TooSmall(_)) => Ok(Mark::Small),
        Err(Fail::Stop(e)) => Err(Fail::Stop(e.clone())),
        Err(_) => Ok(Mark::Large),
    }
}

/// Решение 644: чем бисекция судит объём — полный расчёт (Memo) или проба по правилам (size_rule_bounds.rs).
pub(super) trait Judge: Send {
    /// Пробы одного шага вперёд (пачкой). Ошибок нет.
    fn many(&mut self, ns: &[u64]) -> impl Future<Output = ()> + Send;
    /// Вид объёма. Ошибки: Stop.
    fn mark(&mut self, n: u64) -> impl Future<Output = Result<Mark, Fail>> + Send;
}

impl<C: Curve> Judge for Memo<'_, C> {
    async fn many(&mut self, ns: &[u64]) {
        self.at_many(ns).await;
    }

    async fn mark(&mut self, n: u64) -> Result<Mark, Fail> {
        mark_of(&self.at(n).await)
    }
}

/// Бисекция верха: (lo — не «слишком большой», hi — «слишком большой» или None, если не найден). Ошибки: Stop.
pub(super) async fn top<J: Judge>(
    j: &mut J,
    guess: u64,
    steps: u32,
    k: u32,
) -> Result<(u64, Option<u64>), Fail> {
    let mut left = steps;
    let g = guess.max(1);
    let large = j.mark(g).await? == Mark::Large;
    let (mut lo, mut hi) = if large { (0, Some(g)) } else { (g, None) };
    // Оценка не превысила бюджет — растём вдвое, пока не упрёмся (оценка снизу у DEX бывает неточной).
    while hi.is_none() && left > 0 {
        left -= 1;
        let n = lo.saturating_mul(2);
        match j.mark(n).await? {
            Mark::Large => hi = Some(n),
            _ => lo = n,
        }
    }
    let Some(mut hi) = hi else {
        return Ok((lo, None));
    };
    while hi - lo > 1 && left > 0 {
        left -= 1;
        // Решение 336: k проб одной пачкой; первая «слишком большая» по возрастанию — новый верх.
        let pts = probes(lo, hi, k);
        if k > 1 {
            j.many(&pts).await;
        }
        for n in pts {
            if j.mark(n).await? == Mark::Large {
                hi = n;
                break;
            }
            lo = n;
        }
    }
    Ok((lo, Some(hi)))
}

/// Бисекция низа: (lo — «меньше минимума» или 0, n — наименьший не «меньше минимума»). Ошибки: Stop.
pub(super) async fn low<J: Judge>(
    j: &mut J,
    hi: u64,
    steps: u32,
    k: u32,
) -> Result<(u64, u64), Fail> {
    let (mut lo, mut hi, mut left) = (0u64, hi, steps);
    while hi - lo > 1 && left > 0 {
        left -= 1;
        // Решение 336: k проб одной пачкой; первая не «меньше минимума» по возрастанию — новый верх.
        let pts = probes(lo, hi, k);
        if k > 1 {
            j.many(&pts).await;
        }
        for n in pts {
            if j.mark(n).await? != Mark::Small {
                hi = n;
                break;
            }
            lo = n;
        }
    }
    Ok((lo, hi))
}
