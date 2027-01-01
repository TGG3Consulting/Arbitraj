//! Файл: core/return_depth.rs
//! Что делает: решение 682 — кто из наших сделок продаст ту же монету на площадке-цели раньше нас и сколько достанется нам (ATS
//! 25.12.2026: два возврата на одну биржу, каждый считал стакан, будто он один).
//! • Сосед (riders) — «перевод» сюда, «продажа» или «застряла» там; остаток — текущий, в единицах площадки. Ждёт человека,
//!   остановлена, закрыта, «Беру на себя» — не сосед: бот её сам не продаст. Без движения дольше transfer.max_time_s
//!   площадки — тоже: зависшая сделка не держит цель без срока. На бирже монета одна на все сети, на DEX — своя у каждой.
//!   Решение 770 (beside): на бирже — только тот, кто продаст в той же паре: стаканы у пар разные; у DEX пулы общие.
//! • Ahead::sell: total = котировка(их остаток + наш приход), ahead = котировка(их остаток), наша часть — разность
//!   (ride_marginal.rs). Биржа: обе — по ОДНОМУ снимку (After), запрос один. DEX: одновременно, если котировка местная.
//!   Условие DEX: из нашей части вычитаются ВСЕ затраты вне цены полной котировки. Верно, пока вне цены только газ (комиссии
//!   пула и налоги — в цене); у площадки с комиссией вне цены мы заплатили бы и за соседа (осторожная сторона).
//!
//! Кто вызывает: relay_part_target.rs (near, Ahead), relay_value.rs (Ahead::sell), return_again.rs (riders), ride_moved.rs (units),
//! manual_price/near.rs (look, Ahead).
//! От чего зависит: unsettled.rs, coin_account.rs, coin_key.rs, credit_expect.rs, settlement_unit.rs, exec_book.rs, trade_ops.rs,
//! return_depth_book.rs, ride_marginal.rs, ride_pair.rs, venue_ticker.rs, return_again.rs (seen), шлюз (quote_fills, quote_local, снимок).
//! Настройки: своих нет; transfer.max_time_s (по площадке-цели и монете; не задана — сосед считается без срока).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use rust_decimal::Decimal;
use tokio::sync::OnceCell;

use crate::core::types::{Asset, Cash, DexAccountId, Direction, Quote, Side, Unit, VenueId};
use crate::gateway::contract::VenueKind;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::exec_book::Book;
use super::relay_target::Leg;
use super::ride_marginal::later;
use super::{ride_pair, trade_ops};

/// Сосед: его остаток на площадке `at` (площадка-цель — монеты уже там).
pub struct Rider {
    pub id: String,
    pub(super) at: VenueId,
    pub(super) asset: Asset,
    pub(super) qty: Decimal,
    /// За что он там продаст.
    pub(super) cash: Cash,
}

/// Продаст ли сделка на площадке (шапка). Ошибок нет.
fn sells_on(d: &Deal, to: &VenueId) -> bool {
    match d.step {
        Step::Transfer => d.at != *to && d.transit_to.as_ref().unwrap_or(&d.direction.sell_on) == to,
        Step::Selling | Step::Stuck => d.at == *to,
        _ => false,
    }
}

/// Что делает: соседи на площадке (шапка), по порядку ID. Принимает: ядро, ID нашей сделки, площадку, монету. Ошибок нет.
pub fn riders(core: &Core, me: &str, to: &VenueId, a: &Asset) -> Vec<Rider> {
    let ids = super::unsettled::ids(core);
    let old = super::ride_moved::hung(core, to, a);
    let mut out: Vec<Rider> = {
        let deals = lk(&core.inner.deals);
        let live = ids.iter().filter(|id| *id != me).filter_map(|id| deals.get(id));
        live.filter(|d| d.qty > Decimal::ZERO && sells_on(d, to) && !old(d))
            .map(|d| Rider { id: d.id.clone(), at: d.at.clone(), asset: d.asset_at(to).clone(), qty: d.qty, cash: super::deal_cash::planned_at(d, to) })
            .collect()
    };
    let key = super::coin_account::key(to, a);
    out.retain(|r| super::coin_account::key(to, &r.asset) == key);
    out.sort_by(|x, y| x.id.cmp(&y.id));
    out
}

/// Те из них, кто продаст в той же паре, что и наша сделка (шапка). Ошибок нет.
pub(super) fn beside(core: &Core, deal: &Deal, to: &VenueId, a: &Asset) -> Vec<Rider> {
    let own = super::deal_cash::planned_at(deal, to);
    let mut all = riders(core, &deal.id, to, a);
    all.retain(|r| super::coin_ride::same_pair(&r.cash, &own));
    all
}

/// Остаток соседа в единицах площадки: монеты в пути — подтверждённые единицы или последний снимок (как sell_rest::cost).
pub(super) fn units(core: &Core, r: &Rider, to: &VenueId) -> Result<Decimal, String> {
    if r.at == *to {
        return Ok(r.qty);
    }
    let way = Direction { asset: r.asset.clone(), buy_on: r.at.clone(), sell_on: to.clone(), buy_cash: crate::core::types::Cash::Base, sell_cash: crate::core::types::Cash::Base };
    super::credit_expect::units(core, &r.at, to, &r.asset)
        .or_else(|_| super::settlement_unit::ratio(core, &way))
        .and_then(|u| u.to_sell(r.qty))
        .map_err(|e| format!("единицы сделки {}: {e}", r.id))
}

/// Соседи одной оценки: ID и их монеты вместе.
pub struct Near {
    pub ids: String,
    pub off: Result<Decimal, String>,
}

/// Что делает: соседи для оценки цели; кого она видела — в return_again.rs. Возвращает: None — соседей нет. Ошибок нет.
pub fn near(core: &Core, deal: &Deal, to: &VenueId, a: &Asset) -> Option<Near> {
    let list = beside(core, deal, to, a);
    super::return_again::seen(core, &deal.id, to, list.iter().map(|r| r.id.clone()).collect());
    all(core, &list, to)
}

/// То же для показа человеку: кого видела оценка, не записывается (решение 732). Ошибок нет.
pub(super) fn look(core: &Core, deal: &Deal, to: &VenueId, a: &Asset) -> Option<Near> {
    all(core, &beside(core, deal, to, a), to)
}

fn all(core: &Core, list: &[Rider], to: &VenueId) -> Option<Near> {
    let ids: Vec<&str> = list.iter().map(|r| r.id.as_str()).collect();
    (!list.is_empty()).then(|| Near { ids: ids.join(", "), off: list.iter().map(|r| units(core, r, to)).sum() })
}

/// Сколько монет продадут до нас и снимок стакана — один на все расчёты этой оценки (у DEX пуст).
pub struct Ahead {
    off: Decimal,
    book: Arc<OnceCell<Book>>,
    /// За что продаём и мы, и они, и курсы нашей сделки.
    cash: Cash,
    unit: Option<Unit>,
}

/// Продажа нашей части: выручка чистыми, котировка части, сколько монет.
type Sold = (Decimal, Quote, Decimal);

impl Ahead {
    pub(super) fn new(off: Decimal, leg: &Leg) -> Self { Ahead { off, book: Arc::default(), cash: leg.cash.clone(), unit: leg.unit.clone() } }

    /// Та же оценка по тому же снимку, но без соседей. Ошибок нет.
    pub(super) fn alone(&self) -> Self { Ahead { off: Decimal::ZERO, book: self.book.clone(), cash: self.cash.clone(), unit: self.unit.clone() } }

    /// Снимок биржи не взят. Ошибок нет.
    pub(super) fn no_book(&self) -> bool { self.book.get().is_none() }

    /// Что делает: продажа `n` монет на `to` после соседей, в куче. Принимает: ядро, кошелёк цели, цель, монету, приход.
    /// Возвращает: Sold; глубины не осталось — нули. Ошибки: как trade_ops::sell_value.
    pub fn sell<'a>(&'a self, core: &'a Core, acc: Option<&'a DexAccountId>, to: &'a VenueId, a: &'a Asset, n: Decimal) -> Pin<Box<dyn Future<Output = Result<Sold, String>> + Send + 'a>> {
        Box::pin(async move {
            if trade_ops::kind(core, to)? == VenueKind::Cex { self.cex(core, acc, to, a, n).await } else { self.dex(core, acc, to, a, n).await }
        })
    }

    /// Биржа: обе котировки по одному снимку, комиссия — прежним кодом trade_ops.rs.
    async fn cex(&self, core: &Core, acc: Option<&DexAccountId>, to: &VenueId, a: &Asset, n: Decimal) -> Result<Sold, String> {
        let take = || super::deep_book::book(core, to, a, &self.cash, self.off + n); // Решение 751: сразу на соседей и нас.
        let b = self.book.get_or_try_init(take).await.map_err(|e| e.message)?;
        let ours = super::return_depth_book::after(b, self.off)?;
        let q = ours.snap.price(n).await.map_err(|e| format!("{}: {}", to.0, e.message))?;
        let left = q.fillable_qty;
        if left.is_zero() {
            return Ok((left, q, left));
        }
        let got = trade_ops::sell_quote_unit(core, acc, to, a, &self.cash, left, None, Some(ours), self.unit.as_ref()).await;
        got.map(|(_, (v, q, _))| (v, q, left)).map_err(|e| e.message)
    }

    /// DEX: пара котировок; глубины на всех нет — ещё раз на остаток после соседей.
    async fn dex(&self, core: &Core, acc: Option<&DexAccountId>, to: &VenueId, a: &Asset, n: Decimal) -> Result<Sold, String> {
        let gw = core.inner.deps.gw.get_as(to, acc).await.map_err(|e| e.message)?;
        let on = super::venue_ticker::on_venue(core, a, to);
        let ask = super::ask::Ask::of_coin(gw.as_ref(), on, &self.cash, None);
        let local = ask.local_view(Side::Sell);
        let why = match self.pair(core, acc, to, a, n, local).await {
            Err(e) => e,
            ok => return ok,
        };
        let fills = ask.fillable(Side::Sell, self.off + n).await.map_err(|e| e.message)?;
        if fills >= self.off + n {
            return Err(why);
        }
        let left = fills - self.off;
        let zero = Decimal::ZERO;
        if left > zero {
            return self.pair(core, acc, to, a, left, local).await;
        }
        let (venue, asset, side, at) = (to.clone(), a.clone(), Side::Sell, chrono::Utc::now());
        let q = Quote { venue, asset, side, qty: n, fillable_qty: zero, avg_price: zero, costs: vec![], route: None, signal_route: None, pick: None, at, cash: Cash::Base, raw: None };
        Ok((zero, q, zero))
    }

    /// Пара котировок DEX на соседей и `n` наших монет (все исполнимы). Газ — одного нашего обмена.
    async fn pair(&self, core: &Core, acc: Option<&DexAccountId>, to: &VenueId, a: &Asset, n: Decimal, local: bool) -> Result<Sold, String> {
        let total = Box::pin(self.value(core, acc, to, a, self.off + n));
        if self.off.is_zero() {
            return total.await.map(|(v, q)| (v, q, n));
        }
        let ahead = Box::pin(self.value(core, acc, to, a, self.off));
        let ((v, t), (_, h)) = if local { ride_pair::together(total, ahead).await? } else { ride_pair::one_by_one(total, ahead).await? };
        let q = later(&t, &h, n, self.off);
        let outside = (self.off + n) * t.avg_price - v;
        Ok((n * q.avg_price - outside, q, n))
    }
    /// Выручка и котировка `n` монет в нашей паре. Ошибки: как у trade_ops::sell_value.
    async fn value(&self, core: &Core, acc: Option<&DexAccountId>, to: &VenueId, a: &Asset, n: Decimal) -> Result<(Decimal, Quote), String> {
        let got = trade_ops::sell_quote_unit(core, acc, to, a, &self.cash, n, None, None, self.unit.as_ref()).await;
        got.map(|(_, (v, q, _))| (v, q)).map_err(|e| e.message)
    }
}
