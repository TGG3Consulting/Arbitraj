//! Файл: replay/source.rs
//! Что делает: этап 6 — офлайн-источник полного расчёта (core/costs_source.rs Source) для модели costs::evaluate_with
//! на записанных данных. Модель затрат одна (costs.rs); источник отличается только данными:
//! - сторона биржи — стакан момента (запись эпизода или окно, window_at.rs) через FrozenBook (gateway/frozen.rs: та
//!   же котировка и худшая цена, что у снимка бота); ставка комиссии тейкера — из котировки этой стороны в записанном
//!   расчёте (uncapped_replay_plan.rs fee_of);
//! - сторона DEX — ТОЛЬКО приблизительно (dex_side.rs): постоянная цена записанной котировки, затраты котировки
//!   расчёта (газ как есть, прочие пропорционально — uncapped_replay_plan.rs dex_quote);
//! - вывод с A, возврат USDT, курсы затрат — из записанного расчёта (core/plan_costs.rs, как у uncapped_replay.rs).
//!
//! Кто вызывает: replay/run.rs.
//! От чего зависит: costs_source.rs, plan_costs.rs, uncapped_replay_plan.rs, gateway/frozen.rs, core/types.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::convert::Rates;
use crate::core::costs_source::Source;
use crate::core::dirctx::DirCtx;
use crate::core::plan_costs::PlanCosts;
use crate::core::size::Fail;
use crate::core::types::{Cost, Direction, OrderBook, OwnBook, OwnPx, Px, Quote, Side};
use crate::core::uncapped_replay_plan::{dex_quote, fee_of};
use crate::gateway::frozen::FrozenBook;

/// Одна сторона направления.
pub enum Leg {
    /// Биржа: стакан момента.
    Book(Box<FrozenBook>),
    /// DEX: записанная котировка с постоянной ценой (приблизительно).
    Dex(Box<Quote>),
}

impl Leg {
    /// Что делает: сторона биржи по стакану момента и котировке той же стороны в записанном расчёте (ставка
    /// комиссии). Принимает: направление, стакан, сторону, котировку расчёта, котируемую монету площадки.
    /// Возвращает: Leg::Book. Ошибки: текст — комиссия расчёта без базы (fee_of).
    pub fn book(
        d: &Direction,
        ob: OrderBook,
        side: Side,
        q: &Quote,
        quote: &str,
    ) -> Result<Leg, String> {
        Ok(Leg::Book(Box::new(FrozenBook {
            venue: ob.venue.clone(),
            asset: d.asset.clone(),
            side,
            fee: fee_of(q, &d.asset.ticker, quote)?,
            taken_at: ob.received_at,
            book: ob,
        })))
    }

    /// Котировка стороны на объём. Ошибок нет.
    fn quote(&self, qty: Decimal) -> Quote {
        match self {
            Leg::Book(b) => b.price(qty),
            Leg::Dex(p) => dex_quote(p, qty),
        }
    }
}

/// Офлайн-источник (см. шапку).
pub struct Offline {
    pub buy: Leg,
    pub sell: Leg,
    pub plan: PlanCosts,
}

impl Source for Offline {
    /// Котировка стороны (стакан момента или постоянная цена DEX). Ошибок нет.
    async fn quote(&self, _d: &Direction, sell: bool, qty: Decimal) -> Result<Quote, Fail> {
        Ok(if sell {
            self.sell.quote(qty)
        } else {
            self.buy.quote(qty)
        })
    }

    /// Биржа — самый глубокий нужный уровень стакана момента; DEX — средняя цена (как uncapped_replay.rs).
    /// Ошибки: Stop — глубины записанного стакана не хватает.
    fn worst(
        &self,
        d: &Direction,
        sell: bool,
        qty: Decimal,
        avg: Decimal,
    ) -> Result<Px, Fail> {
        let (leg, v, side) = if sell {
            (&self.sell, &d.sell_on, Side::Sell)
        } else {
            (&self.buy, &d.buy_on, Side::Buy)
        };
        match leg {
            Leg::Dex(_) => Ok(Px::same(OwnPx::new(avg))),
            Leg::Book(b) => OwnBook::new(&b.book).deepest(side, qty).map(Px::same).ok_or_else(|| {
                Fail::Stop(format!(
                    "{}: глубины записанного стакана не хватает на {qty}",
                    v.0
                ))
            }),
        }
    }

    /// Затраты «перевод» записанного расчёта (plan_costs.rs withdraw). Ошибок нет.
    async fn withdraw(&self, cx: &DirCtx, amount: Decimal) -> Result<Vec<Cost>, Fail> {
        Ok(self.plan.withdraw(cx, amount))
    }

    /// Затраты «возврат USDT» записанного расчёта. Ошибок нет.
    async fn ret(&self, _cx: &DirCtx, _amount: Decimal) -> Result<Vec<Cost>, Fail> {
        Ok(self.plan.ret())
    }

    /// Курсы из записанного расчёта. Ошибки: TooLarge — валюты затраты в нём нет (решение 239).
    async fn rates(
        &self,
        cx: &DirCtx,
        coin: &str,
        coin_price: Decimal,
        must: &[Cost],
    ) -> Result<Rates, Fail> {
        self.plan.rates(cx, coin, coin_price, must)
    }
}
