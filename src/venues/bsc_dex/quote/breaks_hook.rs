//! Файл: venues/bsc_dex/quote/breaks_hook.rs
//! Что делает: решение 344 (изломы для подбора объёма) × «335 (лесенка влияния)», ревью 3 — ступени лесенки влияния
//! крючка B/C пула шага монеты как изломы выхода: на входе точки лесенки у влияния в котировке излом (quote/hook_rule.rs
//! at, решение 406: max(хорда, продолжение наклона прошлого участка), не выше ближайшей большей точки), подбор объёма
//! должен такие объёмы видеть. Изломы ВНУТРИ участка (где хорда и продолжение наклона пересекаются и где значение
//! упирается в потолок большей точки) здесь не отдаются: зависимость между точками кусочно-линейная и непрерывная, а
//! точки лесенки — её единственные изломы, которые известны без расчёта по каждому участку. Перевод входа точки в объём
//! монеты стороны — как у изломов пула (quote/breaks.rs):
//! - продажа: вход точки — монета на пул доли ⇒ q = x / (доля · keep);
//! - покупка: вход точки — встречный токен; монета доли — выход пула на этом входе (наша математика по памяти, без
//!   узла) · keep ⇒ q = выход · keep / доля. Расчёт неполный — точка не отдаётся.
//!
//! Кто вызывает: quote/breaks.rs.
//! От чего зависит: quote/select.rs (лесенка в допуске), quote/pool_quote.rs, num.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::Side;

use super::super::num;
use super::super::pools::registry::Entry;
use super::Quoting;

/// Что делает: объёмы монеты стороны на ступенях лесенки (см. шапку). Принимает: окружение котировки, пул, сторону,
/// decimals USDT, (доля, keep), decimals монеты. Возвращает: объёмы (без порядка); пул не допущен или без лесенки —
/// пусто. Ошибок нет.
pub fn steps(
    q: &Quoting,
    e: &Entry,
    side: Side,
    usdt_dec: u8,
    (share, k): (Decimal, Decimal),
    dec: u8,
) -> Vec<Decimal> {
    // Решение 584: ворота исполнителя (как quote/breaks.rs).
    let Ok(u) = super::select::usable_via(q, e, side, usdt_dec, super::super::pools::v4_native_gate::Gate::Exec) else {
        return Vec::new();
    };
    let Some(steps) = u.hook.steps else {
        return Vec::new();
    };
    if share <= Decimal::ZERO || k <= Decimal::ZERO {
        return Vec::new();
    }
    steps
        .iter()
        .filter_map(|s| match side {
            Side::Sell => num::to_decimal(s.amount_in, dec).map(|x| x / (share * k)),
            Side::Buy => {
                let out = super::pool_quote::swap(&q.ctx, e, e.usdt, true, s.amount_in).ok()?;
                let x = num::to_decimal(out.amount_out, dec).filter(|_| out.complete)?;
                Some(x * k / share)
            }
        })
        .collect()
}
