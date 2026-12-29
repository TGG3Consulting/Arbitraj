//! Файл: core/size_loss_judge.rs
//! Что делает: живые входы короткой проверки убытка (решение 644, часть Б): свидетели из полных расчётов подбора, один снимок
//! стакана биржи, граница 372 на нём (size_live.rs bound_sides) — и ответ формулы (size_loss.rs enough). Классы «не
//! проверяется»: sides, settlement, kyber, ride, no_price, rfq, stale, overflow и классы границы.
//! moved — менялся ли маршрут объёма с начала расчёта: по пулам в памяти ядра.
//! Кто вызывает: core/size_source.rs (Curve::loss кандидата), core/size_loss_run.rs (moved).
//! От чего зависит: core/{size_loss, size_live, frozen, ride_quote, profit}.rs. Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{PoolRef, Side, VenueId};
use crate::gateway::rate_bound::DexBound;

use super::costs::Calc;
use super::dirctx::DirCtx;
use super::engine::Core;
use super::size_loss::{Witness, enough};
use super::size_loss_run::Loss;

/// Что делает: хватает ли расчётов `seen` для отказа. Стакан биржи — один снимок на всю проверку. Принимает: ядро,
/// контекст, полные расчёты по возрастанию объёма, предел объёма по бюджету, пороги (прибыль, %). Ошибок нет.
pub(super) async fn judge(
    core: &Core,
    cx: &DirCtx,
    seen: &[&Calc],
    end: Decimal,
    min: (Decimal, Decimal),
) -> Loss {
    let d = &cx.dir;
    let sells = match (&cx.pair_a, &cx.pair_b) {
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => return Loss::Na("sides"),
    };
    if !cx.units_b_per_a.is_identity() || cx.quote.first() != cx.quote.get(1) {
        return Loss::Na("settlement");
    }
    if super::profit::final_external(core, d) {
        return Loss::Na("kyber");
    }
    if !super::ride_quote::idle(core, d) {
        return Loss::Na("ride");
    }
    let found: Option<Vec<Witness>> = seen.iter().map(|c| Witness::of(c, sells)).collect();
    let Some(w) = found else {
        return Loss::Na("no_price");
    };
    if w.iter().any(Witness::foreign) {
        return Loss::Na("rfq");
    }
    let (venue, side) = if sells {
        (&d.buy_on, Side::Buy)
    } else {
        (&d.sell_on, Side::Sell)
    };
    let Ok(book) = super::frozen::side(core, d, venue, side, cx.unit.as_ref()).await else {
        return Loss::Na("stale");
    };
    let sides = if sells {
        [Some(&book), None]
    } else {
        [None, Some(&book)]
    };
    // Курс DEX в границе — любой: прямые стороны DEX берутся из свидетелей (size_loss.rs).
    let any = DexBound {
        rho: Decimal::ONE,
        ..DexBound::default()
    };
    let base = match super::size_live::bound_sides(core, cx, sides, Some(&any)).await {
        Ok(b) => b,
        Err((class, _)) => return Loss::Na(class),
    };
    match enough(&base, cx, sells, &w, end, min) {
        Some(true) => Loss::Enough(w, sells),
        Some(false) => Loss::Open,
        None => Loss::Na("overflow"),
    }
}

/// Что делает: сменились ли пулы маршрута объёма с момента `since`. Принимает: ядро, площадку DEX, момент, сторону DEX объёма.
/// Возвращает: block — сменился хоть один, unseen — пула в памяти ядра нет, None — все прежние (или маршрута нет). Событие
/// пула, ещё не дошедшее до ядра, не видно. Ошибок нет.
pub fn moved(
    core: &Core,
    dex: &VenueId,
    since: DateTime<Utc>,
    got: &Witness,
) -> Option<&'static str> {
    let market = crate::market_rd!(core.inner.market);
    let at = |r: &PoolRef| Some(market.pools.get(&(dex.clone(), r.clone()))?.received_at);
    let seen: Vec<_> = got.pools.iter().map(at).collect();
    if seen.iter().flatten().any(|t| *t >= since) {
        return Some("block");
    }
    seen.contains(&None).then_some("unseen")
}
