//! Файл: core/size_point.rs (модуль size_curve::size_source::size_point)
//! Что делает: решение 642 — источник точки подбора кандидата. Котировку и долю глубины h спрашивает у площадки методами
//! контракта quote_for_size и quote_fills_for_size: у DEX это память подбора, у биржи — те же quote и quote_fills. Оба, а не
//! один: на продаже доля глубины считается раньше котировки (core/costs_exit.rs), и опору памяти ставит первый из них.
//! Худшая цена, вывод, возврат, курсы — через Live.
//!
//! Идёт докупка монеты (ride_quote.rs) или исход нашей продажи неизвестен (ride_settled.rs) — точка через Live, как раньше, и
//! так до конца этого подбора: короб подбора (gateway/calc_share.rs) наполнен без опоры памяти.
//! Кто вызывает: core/size_source.rs (SizedCurve).
//! От чего зависит: ask.rs, costs_source.rs (Live), costs_quote.rs (classify), dex_account.rs, venue_ticker.rs, ride_quote.rs, ride_settled.rs.
//! Настройки: нет.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rust_decimal::Decimal;

use crate::core::ask::Ask;
use crate::core::convert::Rates;
use crate::core::costs::{Live, Source};
use crate::core::dirctx::DirCtx;
use crate::core::size::Fail;
use crate::core::types::{Asset, Cost, Direction, OwnPx, Quote, Side, VenueId};
use crate::core::{costs_quote, dex_account, ride_quote, ride_settled, venue_ticker};
use crate::gateway::contract::Venue;

/// Источник точки подбора (см. шапку).
pub(super) struct Sizing<'a> {
    pub(super) live: Live<'a>,
    pub(super) plain: &'a AtomicBool,
}

impl Sizing<'_> {
    /// Точку считает подбор сам (не снимок, не докупка, исход нашей продажи известен). Ошибок нет.
    fn own(&self, d: &Direction, sell: bool) -> bool {
        if self.live.src.is_some() || self.plain.load(Ordering::Relaxed) {
            return false;
        }
        let core = self.live.core;
        let own = ride_quote::idle(core, d) && !(sell && ride_settled::unsure(core, d).is_some());
        if !own {
            self.plain.store(true, Ordering::Relaxed);
        }
        own
    }

    /// Площадка стороны (кошелёк направления) и её монета — как в costs_quote.rs fetch и fillable. Ошибки: Stop — как там.
    async fn at(&self, d: &Direction, venue: &VenueId) -> Result<(Arc<dyn Venue>, Asset), Fail> {
        let core = self.live.core;
        let v = dex_account::venue_dir(&core.inner.deps, d, venue).await;
        let v = v.map_err(Fail::Stop)?;
        Ok((v, venue_ticker::on_venue(core, &d.asset, venue)))
    }
}

fn side_of(d: &Direction, sell: bool) -> (&VenueId, Side) {
    if sell {
        (&d.sell_on, Side::Sell)
    } else {
        (&d.buy_on, Side::Buy)
    }
}

impl Source for Sizing<'_> {
    async fn quote(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        if !self.own(d, sell) {
            return Box::pin(self.live.quote(d, sell, qty)).await;
        }
        let (venue, side) = side_of(d, sell);
        let (v, on) = self.at(d, venue).await?;
        let q = Ask::of(v.as_ref(), on, d, sell).price_own_sized(side, qty).await;
        let q = q.map_err(|e| costs_quote::classify(&venue.0, &e))?;
        Ok(venue_ticker::quote_back(self.live.core, &d.asset, venue, q))
    }

    async fn fillable(&self, d: &Direction, sell: bool, qty: Decimal) -> Result<Decimal, Fail> {
        if !self.own(d, sell) {
            return Box::pin(self.live.fillable(d, sell, qty)).await;
        }
        let (venue, side) = side_of(d, sell);
        let (v, on) = self.at(d, venue).await?;
        let f = Ask::of(v.as_ref(), on, d, sell).fillable_sized(side, qty).await;
        let f = f.map_err(|e| costs_quote::classify(&venue.0, &e))?;
        Ok(f.max(Decimal::ZERO))
    }

    fn worst(
        &self,
        d: &Direction,
        sell: bool,
        qty: Decimal,
        avg: Decimal,
    ) -> Result<OwnPx, Fail> {
        self.live.worst(d, sell, qty, avg)
    }

    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.live.withdraw(cx, amount).await
    }

    async fn ret(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        self.live.ret(cx, amount).await
    }

    async fn rates(
        &self,
        cx: &DirCtx,
        coin: &str,
        price: Decimal,
        must: &[Cost],
    ) -> Result<Rates, Fail> {
        self.live.rates(cx, coin, price, must).await
    }
}
