//! Файл: core/size_market.rs
//! Что делает: решение 602 (t159 рев.1) — снимок рынка кандидата для верха прибыли: обе стороны из памяти адаптеров
//! (контракт quote_snapshot), верх U на нём (size_upper.rs) и расчёт точек по нему же — расчёт и верх всегда на одном
//! снимке. Котировки DEX и касательные — только на свободном фоновом месте процессора (gateway/cpu_budget.rs
//! optional_quote): места нет — ошибка сразу.
//! Метод не действует (класс): разные единицы или котируемые монеты сторон (settlement_units, settlement), внешний
//! исполнитель (kyber), идущая докупка (ride — снимок её не видит), снимка нет (stale), классы адаптера
//! (venues/bsc_dex/frozen_upper.rs), вход границы вне допустимого (inputs).
//! Кто вызывает: core/size_check.rs.
//! От чего зависит: core/{frozen, sieve_side, bound_in, size_upper, size_curve, gas_low, cand_wait}.rs, gateway.
//! Настройки: transfer.seen_cost, exec.top_up (как отсев 372).

use async_trait::async_trait;
use rust_decimal::Decimal;

use crate::core::types::{Side, VenueId};
use crate::gateway::cpu_budget::optional_quote;
use crate::gateway::quote_purpose::{self, Purpose};
use crate::gateway::rate_bound::{DexBound, UpperAsk};
use crate::gateway::urgency::{self, Urgency};

use super::bound_in::{SideIn, assemble_for_return};
use super::dirctx::DirCtx;
use super::engine::Core;
use super::frozen::Frozen;
use super::sieve_side::{Got, book, seen};
use super::size::{Curve, Fail};
use super::size_cover::Ground;
use super::size_curve::CoreCurve;
use super::size_upper::{Line, Upper};

/// Метод не действует: класс и причина.
pub type Na = (&'static str, String);

/// Снимок и верх на нём.
pub struct Built {
    pub frozen: Frozen,
    pub up: Upper,
    /// Виды пулов стороны DEX; биржа ↔ биржа — «book».
    pub kinds: Vec<&'static str>,
    /// Сторона DEX (true — продажа) и низ курса газовой монеты, по которому вычтен газ.
    pub dex: Option<(bool, VenueId)>,
    pub gas_price: Decimal,
}

/// Работа верха: фоновый класс, свободное место процессора. Ошибок нет.
async fn spare<F: Future>(work: F) -> F::Output {
    let work = quote_purpose::scope(Purpose::Audit, optional_quote(work));
    urgency::scope(Urgency::Background, work).await
}

/// Что делает: снимок и верх (см. шапку). Принимает: ядро, контекст направления. Ошибки: Na.
pub async fn build(core: &Core, cx: &DirCtx) -> Result<Built, Na> {
    let d = &cx.dir;
    if !cx.units_b_per_a.is_identity() {
        return Err((
            "settlement_units",
            super::bound_in::UNIT_BOUND_UNAVAILABLE.into(),
        ));
    }
    if cx.quote.first() != cx.quote.get(1) {
        return Err((
            super::sieve::SETTLEMENT,
            "котируемые монеты сторон разные".into(),
        ));
    }
    if super::profit::final_external(core, d) {
        return Err((
            "kyber",
            "финальная котировка — у внешнего исполнителя".into(),
        ));
    }
    if !super::ride_quote::idle(core, d) {
        return Err(("ride", "идёт докупка монеты — снимок её не видит".into()));
    }
    let na = |e: String| ("stale", e);
    let a = super::frozen::side(core, d, &d.buy_on, Side::Buy)
        .await
        .map_err(na)?;
    let b = super::frozen::side(core, d, &d.sell_on, Side::Sell)
        .await
        .map_err(na)?;
    let frozen = Frozen {
        a,
        b,
        at: chrono::Utc::now(),
        decided: None,
    };
    let dex = [(false, &d.buy_on), (true, &d.sell_on)]
        .into_iter()
        .find(|(sell, _)| frozen.book(*sell).is_none())
        .map(|(sell, v)| (sell, v.clone()));
    let gas_price = dex
        .as_ref()
        .map_or(Decimal::ZERO, |(_, v)| super::gas_low::price(core, cx, v));
    let (mut gas, mut kinds) = (Decimal::ZERO, vec!["book"]);
    let mut got = Vec::new();
    for (sell, v) in [(false, &d.buy_on), (true, &d.sell_on)] {
        let snap = frozen.side(sell);
        if dex.as_ref().is_some_and(|x| x.0 == sell) {
            let ask = UpperAsk::first(gas_price);
            let l = spare(snap.upper(&ask)).await?;
            (gas, kinds) = (-l.add, l.kinds);
            got.push(Got::Dex(DexBound {
                rho: l.slope,
                pools: 0,
                hops: 0,
                gas,
            }));
        } else {
            let on = super::venue_ticker::on_venue(core, &d.asset, v);
            let side = if sell { Side::Sell } else { Side::Buy };
            got.push(book(snap.clone(), v, side, on.ticker).await?);
        }
    }
    let sides: Vec<SideIn> = got.iter().filter_map(Got::as_in).collect();
    let [ai, bi] = sides.as_slice() else {
        return Err(("no_data", "снимок без стакана".into()));
    };
    let share = cx.return_per_trade && cx.b.info.is_some() && super::coin_ride::top_up_on(core);
    let bound = assemble_for_return(cx, ai, bi, seen(core, cx).as_ref(), share)
        .map_err(|e| ("inputs", e))?;
    let up =
        Upper::new(bound, cx, gas).ok_or_else(|| ("overflow", "верх не вычисляется".into()))?;
    Ok(Built {
        frozen,
        up,
        kinds,
        dex,
        gas_price,
    })
}

/// Снимок для закрытия участков (size_cover.rs).
pub struct Market<'a> {
    pub core: &'a Core,
    pub cx: &'a DirCtx,
    pub frozen: &'a Frozen,
    pub budget: Decimal,
    pub dex: Option<bool>,
    pub gas_price: Decimal,
    /// Точность подбора касательных (доля g).
    pub tol: Decimal,
    /// Держит место profit.calc_concurrency — уступать новым кандидатам (Р2 критики).
    pub polite: bool,
}

#[async_trait]
impl Ground for Market<'_> {
    /// Полный расчёт costs.rs по снимку. Ошибки: Stop (в том числе «нет свободного фонового места»).
    async fn point(&mut self, q: Decimal) -> Result<Option<(Decimal, Decimal)>, String> {
        let mut c = CoreCurve {
            core: self.core,
            cx: self.cx,
            src: Some(self.frozen),
            budget: Some(self.budget),
        };
        match spare(c.at(q)).await {
            Ok(p) if p.invested > self.budget => Ok(None),
            Ok(p) => Ok(Some((p.profit, p.data.profit_pct))),
            Err(Fail::Stop(e)) => Err(e),
            Err(_) => Ok(None),
        }
    }

    /// Касательная адаптера по снимку. Ошибки: класс и причина текстом.
    async fn tangent(
        &mut self,
        x: Decimal,
        k: Decimal,
        want: Decimal,
    ) -> Result<Option<Line>, String> {
        let Some(sell) = self.dex else {
            return Ok(None);
        };
        let ask = UpperAsk {
            at: Some(x),
            k,
            gas_price: self.gas_price,
            want,
            tol: self.tol,
        };
        match spare(self.frozen.side(sell).upper(&ask)).await {
            Ok(l) => Ok(Some(Line {
                slope: l.slope,
                add: l.add,
            })),
            Err((class, why)) => Err(format!("касательная ({class}): {why}")),
        }
    }

    fn free(&self) -> bool {
        !self.polite || super::cand_wait::room(self.core)
    }
}
