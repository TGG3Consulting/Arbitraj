//! Файл: core/cash_route_sale.rs
//! Что делает: решение 770, раздел 5.1 проекта п. 4 и 6 — продажа на DEX за валюту возврата R, а не за валюту сети D (случаи Д2 и Д13а). Цена монеты за R и за D
//! разная, поэтому маршруты делятся по валюте продажи:
//! - первая валюта (меньше обменов, при равенстве — D) — основная: контекст расчёта продаёт за неё (into), по ней идёт подбор объёма;
//! - остальные (Routes.other) сравниваются с ней один раз, на найденном объёме, по пулам в памяти (pick) — рядом с окончательным расчётом основной. Второй
//!   окончательный расчёт — только если лучше другая. Валюта одна или есть прямой возврат с продажей за D (cash_route.rs keep) — ни одного вопроса сверх прежних;
//! - у основной валюты нет пути продажи или ранний выход подбора «ниже порога» — подбор идёт за следующую (next): направление не закрывается; отказали обе —
//!   в причине обе (both);
//! - направление плана прежнее: продажа — в основной валюте площадки (homed); за что продаём, говорит маршрут плана (Route.sold → Deal.cash.dex_out), и снимок
//!   момента решения берётся у площадки за неё (sale_dir).
//!
//! K валюты R у кошелька DEX — биржи направления: своих курсов у площадки DEX нет.
//! Кто вызывает: dirctx.rs (into), profit.rs (next, both), cash_route_final.rs (pick), size_curve.rs и cash_route_final.rs (homed), frozen.rs (sale_dir), partial.rs (held). От чего зависит: cash_route.rs,
//! cash_route_cost.rs, ask.rs, cash_unit.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{Cash, Direction, Side, Unit};

use super::cash_route::{Route, Routes};
use super::cash_route_cost::{self as cost, Amount, Wallet};
use super::costs::Calc;
use super::deal::Deal;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::profit::Verdict;

/// Маршруты по валюте продажи на DEX, порядок прежний. Ошибок нет.
pub(super) fn split(all: Vec<Route>) -> Vec<Vec<Route>> {
    let mut out: Vec<Vec<Route>> = vec![];
    for r in all {
        match out.iter_mut().find(|had| had[0].sold == r.sold) {
            Some(had) => had.push(r),
            None => out.push(vec![r]),
        }
    }
    out
}

/// Направление расчёта и его курсы: продажа — за валюту основного маршрута. Продаём за валюту сети — всё прежнее. Ошибок нет.
pub(super) fn into(dir: &Direction, routes: Option<&Routes>, unit: Option<Unit>) -> (Direction, Option<Unit>) {
    let Some(r) = routes.filter(|r| r.sells().any(|c| !c.is_base())) else { return (dir.clone(), unit) };
    let unit = unit.map(|u| Unit { rates: u.rates.also(&dir.sell_on, &dir.buy_on), base: u.base });
    (over(dir, r.sold()), unit)
}

/// То же направление с продажей за `sold`. Ошибок нет.
fn over(dir: &Direction, sold: &Cash) -> Direction {
    if sold.is_base() { dir.clone() } else { Direction { sell_cash: sold.clone(), ..dir.clone() } }
}

/// Контекст со следующей валютой продажи вместо основной и её тикер: у основной объём не нашёлся или мал. None — других валют нет. Ошибок нет.
pub(super) fn next(mut cx: DirCtx) -> Option<(DirCtx, String)> {
    let routes = cx.cash.as_mut()?;
    if routes.other.is_empty() {
        return None;
    }
    let all: Vec<Route> = std::mem::take(&mut routes.other).into_iter().flatten().collect();
    cx.dir.sell_cash = all[0].sold.clone();
    let cur = all[0].asset.ticker.clone();
    cx.cash = Some(Routes::of(all));
    Some((cx, cur))
}

/// Контекст довоза уже купленного (partial.rs): продажа — за валюту плана сделки, за неё сделка и продаст; другая — только если этой среди маршрутов больше нет. Объём известен — обмен выручки на
/// кошельке спрашивают на её сумму, а не на верхний объём подбора: там цена хуже настоящей. Ошибок нет.
pub(super) fn held(mut cx: DirCtx, deal: &Deal) -> DirCtx {
    let Some(routes) = cx.cash.as_mut() else { return cx };
    let plan = deal.cash.as_ref().and_then(|c| c.dex_out.as_ref());
    let same = |sold: &Cash| match (sold, plan) {
        (Cash::Token(x), Some(r)) => Some(x.1) == r.contract,
        (sold, None) => sold.is_base(),
        _ => false,
    };
    if !same(routes.sold())
        && let Some(i) = routes.other.iter().position(|g| same(&g[0].sold))
    {
        routes.all = routes.other.swap_remove(i);
        cx.dir.sell_cash = routes.sold().clone();
    }
    routes.wallet = Wallet::last();
    cx
}

/// Итог по двум валютам продажи: сделка следующей или отказ с причинами обеих, лучший расчёт — с большей прибылью. Принимает: отказ основной, тикер
/// следующей, её итог. Ошибок нет.
pub(super) fn both((main, had): (String, Option<Calc>), cur: &str, other: Verdict) -> Verdict {
    let Verdict::Reject { reason, best } = other else { return other };
    let best = match (had, best) {
        (Some(a), Some(b)) => Some(if b.profit_usd > a.profit_usd { b } else { a }),
        (a, b) => a.or(b),
    };
    Verdict::Reject { reason: format!("{main}; следующая валюта продажи, {cur}: {reason}"), best }
}

/// План — со своим направлением: валюта продажи на DEX в него не входит, иначе паузы, группы и память спредов искали бы другое. Ошибок нет.
pub(super) fn homed(mut plan: Calc) -> Calc {
    if matches!(plan.direction.sell_cash, Cash::Token(_)) {
        plan.direction.sell_cash = Cash::Base;
    }
    plan
}

/// Направление вопроса к площадке продажи по плану: у продажи на DEX за R — с этой валютой. Ошибок нет.
pub(super) fn sale_dir(plan: &Calc) -> Direction {
    let route = plan.cash.as_ref().and_then(|c| c.route.as_deref());
    route.map_or_else(|| plan.direction.clone(), |r| over(&plan.direction, &r.sold))
}

/// Что делает: лучшая валюта продажи на найденном объёме — направление вопроса и её маршруты. Чистый итог = выручка − газ продажи − возврат, всё в валюте сети, по
/// снимку пулов; газ перевода с кошелька у всех валют один и в сравнение не входит. Узел и биржи не спрашиваются; валюты считаются рядом, местом счёта финальной
/// котировки: сравнение стоит как одна её котировка. Принимает: ядро, контекст, маршруты, количество покупки. None — валюта одна или ни одна другая не лучше:
/// основная. Ошибок нет.
pub(super) async fn pick<'a>(core: &Core, cx: &DirCtx, routes: &'a Routes, qty: Decimal) -> Option<(Direction, &'a [Route])> {
    if routes.other.is_empty() {
        return None;
    }
    let groups: Vec<&'a [Route]> = std::iter::once(&routes.all).chain(&routes.other).map(Vec::as_slice).collect();
    let work = futures_util::future::join_all(groups.iter().map(|g| Box::pin(net(core, cx, g, qty))));
    let got = crate::gateway::quote_stage::final_scope(work).await;
    // Не посчиталось (None) меньше любого числа; при равенстве остаётся валюта, что раньше.
    let mut best = 0;
    for i in 1..got.len() {
        if got[i] > got[best] {
            best = i;
        }
    }
    let group = groups[best];
    (best > 0).then(|| (Direction { sell_cash: group[0].sold.clone(), ..cx.dir.clone() }, group))
}

/// Чистый итог продажи и возврата по маршрутам одной валюты. None — цены, глубины или возврата нет. Ошибок нет.
async fn net(core: &Core, cx: &DirCtx, group: &[Route], qty: Decimal) -> Option<Decimal> {
    let qty = cx.units_b_per_a.to_sell(qty).ok()?;
    let venue = super::dex_account::venue_dir(&core.inner.deps, &cx.dir, &cx.dir.sell_on).await.ok()?;
    let door = super::ask::Ask::of_coin(venue.as_ref(), cx.on_b(), &group[0].sold, None);
    let view = crate::gateway::quote_stage::memory_only(door.view(Side::Sell)).await.ok()?;
    let q = super::ask::quote_in(view.price_own(qty).await.ok()?, cx.unit.as_ref()).ok()?;
    if q.fillable_qty < qty {
        return None;
    }
    let sum = qty * q.avg_price;
    let own: Vec<_> = q.costs.into_iter().filter(|c| !c.in_price).collect();
    let paid = cost::full(core, cx, &own).await?;
    let amount = Amount { sum, worst: Decimal::ONE };
    let (_, back) = cost::priced(core, cx, group, &Wallet::compare(), amount, super::costs::Live { core, src: None }.shared(&cx.dir)).await.ok()?;
    Some(sum - paid - cost::full(core, cx, &back).await?)
}
