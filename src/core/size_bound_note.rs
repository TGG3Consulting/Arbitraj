//! Файл: core/size_bound_note.rs
//! Что делает: решение 602 (И5 критики) — счётчики одной фоновой сверки (size_check.rs). Счёт — КАНДИДАТОВ, не точек:
//! точки одного кандидата зависимы. По видам пулов МАРШРУТА посчитанных точек (а не набора):
//! - checked — хоть одна точка маршрута с этим видом сверена с верхом на том же снимке;
//! - tight — из них сверка РАБОЧЕГО объёма тесная: верх − расчёт ≤ g у прежнего объёма или у лучшего проходящего (И10).
//!   Малый объём тесен почти всегда и ничего не доказывает — он и прочие точки нужны только для поиска нарушений;
//!   поэтому и рабочий объём на нижнем крае отрезка (у убыточного кандидата) не считается (И12). По
//!   tight решается допуск search (size_ready.rs): слабый верх нарушений не даёт и тогда, когда формула ошиблась;
//! - checked_partial — снимок графа без сохранённых путей: расчёт на нём занижен, в checked и tight не входит.
//!
//! По видам набора: closed_free — закрыт без расчётов сверх прежнего объёма; open — не закрыт; extra_evals — расчётов
//! добора; gain — на снимке нашёлся объём прибыльнее прежнего больше чем на g (ещё строка журнала core.size_gain);
//! early_unproven — ранний выход 337, а отсутствие проходящего не доказано.
//! Кто вызывает: core/{size_check, size_market}.rs. От чего зависит: core/{size_bound_rec, size_cover, size_market}.rs.
//! Настройки: нет.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::PoolRef;
use crate::storage::journal::Level;

use super::costs::Calc;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::size_bound_rec::{add, keys};
use super::size_cover::{Cover, Seen};
use super::size_market::Built;

/// Виды пулов маршрута расчёта; биржа ↔ биржа — «book», пул не из набора — «other». Ошибок нет.
pub fn of_route(
    pools: &[(PoolRef, &'static str)],
    dex: Option<bool>,
    c: &Calc,
) -> Vec<&'static str> {
    let q = match dex {
        Some(true) => &c.sell_quote,
        Some(false) => &c.buy_quote,
        None => return vec!["book"],
    };
    let hops = q.route.iter().flat_map(|r| &r.legs).flat_map(|l| &l.hops);
    let kind = |p: &PoolRef| pools.iter().find(|x| x.0 == *p).map_or("other", |x| x.1);
    let set: BTreeSet<&'static str> = hops.map(|h| kind(&h.pool)).collect();
    set.into_iter().collect()
}

/// Виды пулов маршрутов сверенных точек: (все, с тесной сверкой рабочего объёма — см. шапку). Ошибок нет.
pub fn route_kinds(c: &Cover, gap: Decimal) -> (Vec<&'static str>, Vec<&'static str>) {
    let of = |tight: bool| -> Vec<&'static str> {
        let best = |n: u64| c.start == Some(n) || c.star.is_some_and(|s| s.0 == n);
        let work = |n: u64| n != c.lo && best(n);
        let close = |s: &Seen| s.upper >= s.spot.profit && s.upper - s.spot.profit <= gap;
        let near = |s: &&Seen| !tight || (work(s.n) && close(s));
        let set: BTreeSet<_> = c
            .seen
            .iter()
            .filter(near)
            .flat_map(|s| &s.spot.kinds)
            .collect();
        set.into_iter().copied().collect()
    };
    (of(false), of(true))
}

/// Что делает: счётчики фоновой сверки (см. шапку). Принимает: ядро, контекст, снимок и верх, итог закрытия, (g, ранний
/// выход 337). Ошибок нет.
pub async fn note(core: &Core, cx: &DirCtx, b: &Built, c: &Cover, (gap, early): (Decimal, bool)) {
    let (all, near) = route_kinds(c, gap);
    let one = |kinds: &[&'static str], name: &str| {
        for k in keys(b, kinds) {
            add(&k, name, 1);
        }
    };
    if b.partial {
        one(&all, "checked_partial");
    } else {
        one(&all, "checked");
        one(&near, "tight");
    }
    // Прежний объём — первый расчёт; остальные — добор.
    let more = c.evals.saturating_sub(1);
    let gain = c
        .star
        .map(|s| s.1)
        .zip(c.first)
        .map(|(s, f)| s - f)
        .filter(|g| *g > gap);
    let open = c.stop.is_some();
    for (on, name) in [
        (!open && more == 0, "closed_free"),
        (open, "open"),
        (gain.is_some(), "gain"),
        (early && (open || c.star.is_some()), "early_unproven"),
    ] {
        if on {
            one(&b.kinds, name);
        }
    }
    for k in keys(b, &b.kinds).iter().filter(|_| more > 0) {
        add(k, "extra_evals", u64::from(more));
    }
    let Some(g) = gain else { return };
    let d = &cx.dir;
    let text = format!(
        "{} {} → {}: на снимке после ответа есть объём прибыльнее найденного на {} — подбор недобрал",
        d.asset.ticker,
        d.buy_on.0,
        d.sell_on.0,
        g.round_dp(4)
    );
    let data = json!({ "gain": g, "evals": c.evals, "left": c.left });
    let v = Some(d.buy_on.0.as_str());
    let deps = &core.inner.deps;
    deps.log(Level::Info, "core.size_gain", v, text, Some(data))
        .await;
}
