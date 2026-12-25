//! Файл: core/size_live.rs
//! Что делает: решение 602 (И5 критики) — сверка ЖИВОГО усиленного отсева (sieve_more.rs) со снимком. Отсев берёт верх
//! курса и газ стороны DEX живым путём (контракт rate_bound), а точки сверки считаются по снимку — без этой проверки
//! живой путь в режиме record не проверялся бы. Порядок (size_check.rs, только после ответа):
//! - before — живая сторона DEX до снимка; затем снимок и расчёт точек;
//! - check — нашёлся объём, проходящий пороги, а настоящий sieve_more::verdict по живой стороне DEX и стакану снимка
//!   «отсёк бы» его ⇒ нарушение. У живой стороны DEX, взятой до и после точек, верх курса и газ В МОНЕТАХ должны
//!   совпасть — иначе рынок сдвинулся и сравнивать нечего (счётчик live_moved). Газ в валюте учёта берётся меньший из
//!   двух: курс газовой монеты дрожит с каждым стаканом (И11).
//!
//! Здесь же — сборка границы 372 из снимка (bound) и виды пулов живой стороны (ways) для допуска search.
//! Кто вызывает: core/{size_check, size_market, size_topup, size_loss_run}.rs, тесты (judge).
//! От чего зависит: core/{sieve_side, bound_in, gas_low, sieve_more, size_bound_rec}.rs.
//! Настройки: transfer.seen_cost, exec.top_up (как отсев 372).

use rust_decimal::Decimal;

use crate::core::types::{Direction, Side, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::frozen::QuoteSnapshot;
use crate::gateway::rate_bound::{DexBound, without_empty};

use super::bound::Bound;
use super::bound_in::{SideIn, assemble_for_return};
use super::dirctx::DirCtx;
use super::engine::{Core, rd};
use super::frozen::Frozen;
use super::sieve_side::{Got, book, seen, side};
use super::size_bound_rec as rec;
use super::size_market::{Built, Na};

/// Живая сторона DEX: верх курса с видами пулов и газ в валюте учёта. None — биржа ↔ биржа.
#[derive(Debug, Clone, PartialEq)]
pub struct Live(pub Option<(DexBound, Decimal)>);

/// Что делает: сторона DEX направления: (продажа ли, площадка). None — обе стороны биржи. Ошибок нет.
pub(super) fn dex_of(core: &Core, d: &Direction) -> Option<(bool, VenueId)> {
    // Копия: замок списка площадок отпущен до любого другого вызова.
    let kinds = rd(&core.inner.kinds).clone();
    let listed = |v: &VenueId| kinds.iter().any(|(id, k)| id == v && *k == VenueKind::Dex);
    [(false, &d.buy_on), (true, &d.sell_on)]
        .into_iter()
        .find(|(_, v)| listed(v))
        .map(|(sell, v)| (sell, v.clone()))
}

/// Верх курса стороны DEX, как у отсева. Возвращает: None — обе стороны биржи. Ошибки: Na.
async fn dex(core: &Core, d: &Direction) -> Result<Option<DexBound>, Na> {
    let Some((sell, v)) = dex_of(core, d) else {
        return Ok(None);
    };
    let s = if sell { Side::Sell } else { Side::Buy };
    // Решение 632: этот файл работает только при заданной size.bound_mode — верх берётся без пустых пулов, как в search.
    match without_empty(side(core, d, &v, s)).await? {
        Got::Dex(b) => Ok(Some(b)),
        Got::Book(..) => Err(("no_data", "у стороны DEX — стакан".into())),
    }
}

/// Что делает: тип направления и виды пулов живой стороны — по ним решается, действует ли search (size_ready.rs). Только
/// память. Ошибки: Na.
pub(super) async fn ways(
    core: &Core,
    d: &Direction,
) -> Result<(&'static str, Vec<&'static str>), Na> {
    let way = rec::way(dex_of(core, d).map(|x| x.0));
    Ok((way, dex(core, d).await?.map_or(vec!["book"], |b| b.kinds)))
}

/// Что делает: живая сторона DEX сейчас (см. шапку). Принимает: ядро, контекст. Ошибки: Na.
pub(super) async fn before(core: &Core, cx: &DirCtx) -> Result<Live, Na> {
    let Some(b) = dex(core, &cx.dir).await? else {
        return Ok(Live(None));
    };
    let v = dex_of(core, &cx.dir).map(|x| x.1);
    let gas = v.map_or(Decimal::ZERO, |v| super::gas_low::usd(core, cx, &v, b.gas));
    Ok(Live(Some((b, gas))))
}

/// Что делает: граница 372 на снимке: биржи — стаканы снимка, DEX — данный верх курса. Принимает: ядро, контекст, снимок,
/// верх стороны DEX (None — обе стороны биржи). Ошибки: Na.
pub(super) async fn bound(
    core: &Core,
    cx: &DirCtx,
    frozen: &Frozen,
    dex: Option<&DexBound>,
) -> Result<Bound, Na> {
    let sides = [Some(frozen.side(false)), Some(frozen.side(true))];
    bound_sides(core, cx, sides, dex).await
}

/// То же по снимкам сторон [покупка, продажа]; None — сторона DEX без снимка (644, size_loss_run.rs). Ошибки: Na.
pub(super) async fn bound_sides(
    core: &Core,
    cx: &DirCtx,
    sides: [Option<&QuoteSnapshot>; 2],
    dex: Option<&DexBound>,
) -> Result<Bound, Na> {
    let d = &cx.dir;
    let mut got = Vec::new();
    for ((sell, v), snap) in [(false, &d.buy_on), (true, &d.sell_on)]
        .into_iter()
        .zip(sides)
    {
        let snap = snap.filter(|s| dex.is_none() || s.book().is_some());
        if let (Some(b), None) = (dex, snap) {
            got.push(Got::Dex(b.clone()));
        } else {
            let snap = snap.ok_or_else(|| ("no_data", "снимка стороны нет".to_string()))?;
            let on = super::venue_ticker::on_venue(core, &d.asset, v);
            let s = if sell { Side::Sell } else { Side::Buy };
            got.push(book(snap.clone(), v, s, on.ticker).await?);
        }
    }
    let sides: Vec<SideIn> = got.iter().filter_map(Got::as_in).collect();
    let [a, b] = sides.as_slice() else {
        return Err(("no_data", "снимок без стакана".into()));
    };
    let share = cx.return_per_trade && cx.b.info.is_some() && super::coin_ride::top_up_on(core);
    assemble_for_return(cx, a, b, seen(core, cx).as_ref(), share).map_err(|e| ("inputs", e))
}

/// Итог сверки живого отсева.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Не отсёк бы.
    Passed,
    /// Курс или газ DEX сменились между замерами — сравнивать нечего.
    Moved,
    /// Отсёк бы (чем) — нарушение.
    Cut(String),
}

/// Что делает: настоящий sieve_more::verdict против объёма, прошедшего пороги на том же рынке (см. шапку). Принимает:
/// контекст, живую сторону до и после точек, границу 372 с живым верхом курса, пороги (USDT, %). Ошибок нет.
pub fn judge(
    cx: &DirCtx,
    (was, now): (&Live, &Live),
    bound: Bound,
    min: (Decimal, Decimal),
) -> Outcome {
    let gas = match (&was.0, &now.0) {
        (None, None) => Decimal::ZERO,
        // Газ в валюте учёта — меньший из двух: курс газовой монеты дрожит, расчёт брал его между замерами.
        (Some(a), Some(b)) if a.0.rho == b.0.rho && a.0.gas == b.0.gas => a.1.min(b.1),
        _ => return Outcome::Moved,
    };
    match super::sieve_more::verdict(bound, cx, gas, min) {
        Some((why, _)) => Outcome::Cut(why),
        None => Outcome::Passed,
    }
}

/// Что делает: сверка живого отсева с объёмом, который на снимке прошёл пороги. Принимает: ядро, контекст, снимок, живую
/// сторону до снимка, пороги (USDT, %). Возвращает: чем отсев отсёк бы его — нарушение; None — не отсёк или сравнивать
/// нечего. Счётчики: live_checked — на пару «тип · вид пула набора» (условие отсева, size_ready.rs); live_empty — то
/// же, когда верх изменило исключение пустых пулов (условие отсева 632); live_moved, live_na.
pub(super) async fn check(
    core: &Core,
    cx: &DirCtx,
    built: &Built,
    was: &Result<Live, Na>,
    min: (Decimal, Decimal),
) -> Option<String> {
    let (Ok(was), Ok(now)) = (was, before(core, cx).await) else {
        rec::bump_plain("live_na");
        return None;
    };
    let Ok(up) = bound(core, cx, &built.frozen, now.0.as_ref().map(|x| &x.0)).await else {
        rec::bump_plain("live_na");
        return None;
    };
    let out = judge(cx, (was, &now), up, min);
    if out == Outcome::Moved {
        rec::bump_plain("live_moved");
        return None;
    }
    for k in rec::keys(built, &built.kinds) {
        rec::add(&k, "live_checked", 1);
    }
    // Решение 632: сверен именно верх, который исключение пустых пулов изменило, — отдельное доказательство для search.
    let trimmed = super::sieve_trim::bound(core, &cx.dir).await;
    super::sieve_trim::checked(
        &rec::keys(built, &built.kinds),
        trimmed.as_ref().map(|x| &x.1),
        now.0.as_ref().map(|x| &x.0),
    );
    match out {
        Outcome::Cut(why) => Some(why),
        _ => None,
    }
}
