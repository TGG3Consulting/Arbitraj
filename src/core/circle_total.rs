//! Файл: core/circle_total.rs
//! Что делает: решение 667 — свой общий лимит дня у кругов DEX ↔ DEX: risk.max_daily_loss_total_usd на паре «DEX ↔ DEX».
//! - Не задан — как раньше: убыток кругов входит в общий итог дня и может поставить «Стоп» всей системе (сети).
//! - Задан — итог кругов и обмена их выручки из общего лимита вычтен (apart): «Стоп» считает только сделки с биржами. Круги
//!   стоят по своему пределу (refusal): убыток их пар этой сети со «Сбросить лимит дня» дошёл до него — новые круги не
//!   начинаются до нового дня UTC или сброса; отметок и «Стопа» нет, причина — в журнале круга.
//!
//! Итог дня на экране прежний — все сделки вместе; отдельно считается только лимит. Сколько было у кругов в момент общего
//! сброса, хранит отметка сброса (LimitReset.circles_usd): смена настройки после сброса лимит не сдвигает.
//! Кто вызывает: core/{daily_limit, daily_net}.rs (apart, sum), core/circle_gate.rs (own, refusal).
//! От чего зависит: day_view.rs, day_pair.rs, day_pair_cycle.rs, settings/circle_view.rs.
//! Настройки: risk.max_daily_loss_total_usd [пара DEX ↔ DEX].

use std::collections::BTreeMap;
use std::str::FromStr;

use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::settings::venue_dir::DirKind;

use super::day_view::{DayView, LimitReset, LimitView, PairDay};
use super::engine::Core;

/// Свой общий лимит кругов. None — не задан. Ошибок нет.
pub fn own(core: &Core) -> Option<Decimal> {
    let v = core.inner.deps.settings.circle_own("risk.max_daily_loss_total_usd")?;
    Decimal::from_str(v.as_str()?).ok()
}

/// Итог дня пар «DEX ↔ DEX»: всех (`net` = None) или одной сети. Ошибок нет.
pub fn sum(pairs: &BTreeMap<String, PairDay>, net: Option<&str>) -> Decimal {
    let circle = |p: &str| super::day_pair::kind_of(p) == Some(DirKind::DexDex);
    let here = |p: &str| net.is_none() || super::day_pair_cycle::chain_of(p) == net;
    pairs.iter().filter(|(p, _)| circle(p) && here(p)).map(|(_, x)| x.result_usd).sum()
}

/// Состояние общего лимита (`max`) по итогу `result`: у кругов есть свой — их часть вычтена и из итога, и из отметки сброса.
/// Принимает: ядро, лимит, отметку сброса, день, итог, пары дня, сеть (None — вся система). Ошибок нет.
pub fn apart(
    core: &Core,
    max: Decimal,
    reset: Option<&LimitReset>,
    date: NaiveDate,
    (result, pairs, net): (Decimal, &BTreeMap<String, PairDay>, Option<&str>),
) -> LimitView {
    if own(core).is_none() {
        return LimitView::of(max, reset, date, result);
    }
    let mark = reset.map(|r| LimitReset { base_usd: r.base_usd - r.circles_usd, ..r.clone() });
    LimitView::of(max, mark.as_ref(), date, result - sum(pairs, net))
}

/// Отказ кругу по своему общему лимиту. Принимает: лимит, день, id пары круга. Возвращает: None — не превышен. Ошибок нет.
pub fn refusal(max: Decimal, day: &DayView, pair: &str) -> Option<String> {
    let x = day.pairs.get(pair)?;
    let l = LimitView::of(max, x.limit_reset.as_ref(), day.date, x.result_usd);
    l.exceeded.then(|| {
        format!(
            "круги {} стоят: убыток за день {} больше их общего лимита {} (risk.max_daily_loss_total_usd пары «DEX ↔ DEX»); \
             сделки с биржами торгуют",
            super::day_pair::label(pair),
            l.loss_usd.round_dp(2),
            l.max_usd
        )
    })
}
