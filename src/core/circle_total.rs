//! Файл: core/circle_total.rs
//! Что делает: решение 667 — свой общий лимит дня у кругов DEX ↔ DEX: risk.max_daily_loss_total_usd на паре «DEX ↔ DEX».
//! - Не задан — как раньше: убыток кругов входит в общий итог дня и может поставить «Стоп» всей системе (сети).
//! - Задан — итог кругов и обмена их выручки из общего лимита вычтен (apart): «Стоп» считает только сделки с биржами. Круги
//!   стоят по своему пределу (refusal): их убыток со «Сбросить лимит дня» дошёл до него — новые круги не начинаются до нового
//!   дня UTC или сброса; отметок и «Стопа» нет, причина — в журнале круга. Предел у пары один на все сети, поэтому и убыток —
//!   сумма кругов всех сетей (валюты сетей — доллары: USDT, USDC — складываются один к одному).
//!
//! Итог дня на экране прежний — все сделки вместе; отдельно считается только лимит. Сколько было у кругов в момент общего
//! сброса, хранит отметка сброса (LimitReset.circles_usd): смена настройки после сброса лимит не сдвигает. В отметке, сделанной
//! до 667, этого числа нет — оно берётся из отметок самих пар: общий сброс ставит их в тот же миг (at_reset). Пару после того
//! сбрасывали отдельно — узнать нельзя, и до нового дня лимит считает круги вместе с биржами, как раньше.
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

/// Пары «DEX ↔ DEX» дня: всех сетей (`net` = None) или одной. Ошибок нет.
fn circles<'a>(pairs: &'a BTreeMap<String, PairDay>, net: Option<&'a str>) -> impl Iterator<Item = &'a PairDay> {
    let circle = |p: &str| super::day_pair::kind_of(p) == Some(DirKind::DexDex);
    let here = move |p: &str| net.is_none() || super::day_pair_cycle::chain_of(p) == net;
    pairs.iter().filter(move |(p, _)| circle(p) && here(p)).map(|(_, x)| x)
}

/// Итог дня кругов: всех сетей или одной. Ошибок нет.
pub fn sum(pairs: &BTreeMap<String, PairDay>, net: Option<&str>) -> Decimal {
    circles(pairs, net).map(|x| x.result_usd).sum()
}

/// Итог кругов в момент общего сброса `r` по отметкам самих пар. None — отметки того же мига есть не у всех. Ошибок нет.
fn at_reset(r: &LimitReset, pairs: &BTreeMap<String, PairDay>, net: Option<&str>) -> Option<Decimal> {
    circles(pairs, net).map(|x| x.limit_reset.as_ref().filter(|p| p.at == r.at).map(|p| p.base_usd)).sum()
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
    let now = sum(pairs, net);
    let mark = reset.map(|r| {
        let then = r.circles_usd.or_else(|| at_reset(r, pairs, net)).unwrap_or(now);
        LimitReset { base_usd: r.base_usd - then, ..r.clone() }
    });
    // Отметка чужого дня не действует (LimitView::of) — вычитается только итог.
    LimitView::of(max, mark.as_ref(), date, result - now)
}

/// Отказ кругу по своему общему лимиту: убыток кругов всех сетей после их сбросов. Принимает: лимит, день. None — не
/// превышен. Ошибок нет.
pub fn refusal(max: Decimal, day: &DayView) -> Option<String> {
    let mark = |x: &PairDay| x.limit_reset.as_ref().filter(|r| r.at.date_naive() == day.date).map(|r| r.base_usd);
    let loss: Decimal = circles(&day.pairs, None).map(|x| mark(x).unwrap_or_default() - x.result_usd).sum();
    (loss >= max).then(|| {
        format!(
            "круги DEX ↔ DEX стоят: убыток за день {} больше их общего лимита {max} (risk.max_daily_loss_total_usd пары \
             «DEX ↔ DEX»); сделки с биржами торгуют",
            loss.round_dp(2)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn mark(at: DateTime<Utc>, base: &str) -> LimitReset {
        LimitReset { at, base_usd: d(base), by: "тест".into(), circles_usd: None }
    }

    /// Убытки двух записанных сделок отчёта 05.11 — кругами двух сетей; рядом сделка с биржей.
    fn day() -> DayView {
        let mut day = DayView::default();
        for (p, x) in [("dex_dex@base", "-7.9757"), ("dex_dex@ethereum", "-0.4853"), ("mexc:cex_dex@base", "-1.3198")] {
            day.pairs.insert(p.into(), PairDay { result_usd: d(x), ..Default::default() });
        }
        day
    }

    #[test]
    fn one_limit_counts_circles_of_all_networks() {
        let mut day = day();
        assert!(refusal(d("8.4"), &day).is_some_and(|w| w.contains("8.46")));
        assert_eq!(refusal(d("8.5"), &day), None);
        day.pairs.get_mut("dex_dex@base").unwrap().limit_reset = Some(mark(Utc::now(), "-7.9757"));
        assert_eq!(refusal(d("0.49"), &day), None);
        assert!(refusal(d("0.48"), &day).is_some());
    }

    /// Общий сброс сделан сегодня до 667: доля кругов — из отметок пар того же мига, иначе лимит как раньше.
    #[tokio::test]
    async fn a_reset_made_before_the_update_does_not_shift_the_limit() {
        let core = crate::core::dexdex_flash_tests::core("total667").await;
        let pair = crate::settings::scope::Scope::VenueDir("dex_dex".into());
        let own = Some(serde_json::json!("50"));
        core.inner.deps.settings.set("risk.max_daily_loss_total_usd", pair, own, "тест").await.unwrap();
        let (mut day, at) = (day(), Utc::now());
        // В миг сброса: круги −7, биржа −1; после него круги −1,461, биржа −0,3198.
        let reset = mark(at, "-8");
        let loss = |day: &DayView| {
            let all: Decimal = day.pairs.values().map(|x| x.result_usd).sum();
            apart(&core, d("15"), Some(&reset), day.date, (all, &day.pairs, None)).loss_usd
        };
        assert_eq!(loss(&day), d("1.7808"), "отметок пар нет — круги вместе с биржами");
        for (p, x) in [("dex_dex@base", "-7"), ("dex_dex@ethereum", "0")] {
            day.pairs.get_mut(p).unwrap().limit_reset = Some(mark(at, x));
        }
        assert_eq!(loss(&day), d("0.3198"), "лимит бирж сдвинулся на круги");
    }
}
