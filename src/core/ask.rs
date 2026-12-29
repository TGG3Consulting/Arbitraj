//! Файл: core/ask.rs
//! Что делает: решение 770 — единственная дверь ядра к площадке с вопросом о цене, глубине и коридоре пары. Дверь держит
//! площадку, пару (монета с тикером площадки + валюта пары) и валюту сети; мимо неё вызов площадки не соберётся: контракт
//! принимает Pair, а создаёт Pair только дверь и подписка (сторож tests/ask_door_guard_770.rs).
//! Имена методов двери свои — ни одно не совпадает с методом площадки: сторож отличает обход по тексту.
//! Отсюда же ядро читает память рынка (own_* — в валюте пары, unit_* — в валюте сети) и снимок стороны (View): что читать —
//! цену ордера или число расчёта, решает тип, а не память.
//! Сейчас перевода через K нет (пакет П4.1): дверь отдаёт ответ площадки как есть, тем же запросом, без копий и ожиданий.
//! Кто вызывает: весь расчёт и исполнение ядра (costs_quote.rs, trade_ops.rs, exec_book.rs и другие), report/snap_price.rs.
//! От чего зависит: gateway/contract.rs (Venue), gateway/frozen.rs, core/types (Pair, Cash, Unit, OwnBook, UnitBook), market_read.rs.
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{
    Asset, Cash, DexRoute, Direction, OwnBook, OwnPx, Pair, Px, Quote, Side, Unit, UnitBook, UnitPx, VenueId,
};
use crate::gateway::contract::{LocalSellOrder, Venue};
use crate::gateway::deep_book::Asked;
use crate::gateway::errors::GatewayResult;
use crate::gateway::frozen::QuoteSnapshot;
use crate::gateway::price_band::PriceBand;
use crate::gateway::quote_ahead::AheadSell;
use crate::gateway::rate_bound::{RateBound, UpperAsk, UpperReply};
use crate::gateway::sell_band::SellBand;
use crate::gateway::tap::{TapInfo, TapSink};

use super::market_state::MarketState;

/// Ответ площадки: та же работа, что отдал адаптер, — дверь её не оборачивает.
type Answer<'a, T> = Pin<Box<dyn Future<Output = GatewayResult<T>> + Send + 'a>>;

/// Вопрос к площадке об одной паре.
pub struct Ask<'a> {
    venue: &'a dyn Venue,
    pair: Pair,
    unit: Option<&'a Unit>,
}

/// Валюта пары на стороне направления. Принимает: направление, продажа ли. Ошибок нет.
pub fn cash_of(d: &Direction, sell: bool) -> &Cash {
    if sell { &d.sell_cash } else { &d.buy_cash }
}

impl<'a> Ask<'a> {
    /// Сторона направления: валюта пары — из него. Принимает: площадку стороны, монету с её тикером (venue_ticker::on_venue),
    /// направление, продажа ли. Ошибок нет.
    pub fn of(venue: &'a dyn Venue, on: Asset, d: &Direction, sell: bool) -> Ask<'a> {
        Ask::of_coin(venue, on, cash_of(d, sell), None)
    }

    /// Монета без направления: валюту пары и валюту сети называет вызывающий (None — валюта одна). Ошибок нет.
    pub fn of_coin(venue: &'a dyn Venue, on: Asset, cash: &Cash, unit: Option<&'a Unit>) -> Ask<'a> {
        Ask { venue, pair: Pair::new(on, cash.clone()), unit }
    }

    /// Круги DEX ↔ DEX: без валют и K. Зовёт один файл — core/cycle_curve.rs. Ошибок нет.
    pub fn dex_dex(venue: &'a dyn Venue, on: Asset) -> Ask<'a> {
        Ask::of_coin(venue, on, &Cash::Base, None)
    }

    /// Валюта сети расчёта; None — валюта одна. Ошибок нет.
    pub fn unit(&self) -> Option<&'a Unit> {
        self.unit
    }

    /// Котировка на объём (contract quote). Ошибки: как у площадки.
    pub fn price(&self, side: Side, qty: Decimal) -> Answer<'_, Quote> {
        self.venue.quote(&self.pair, side, qty)
    }

    /// Котировка точки подбора объёма (contract quote_for_size). Ошибки: как у price.
    pub fn price_sized(&self, side: Side, qty: Decimal) -> Answer<'_, Quote> {
        self.venue.quote_for_size(&self.pair, side, qty)
    }

    /// Сколько из объёма исполнимо (contract quote_fills). Ошибки: как у price.
    pub fn fillable(&self, side: Side, qty: Decimal) -> Answer<'_, Decimal> {
        self.venue.quote_fills(&self.pair, side, qty)
    }

    /// То же для точки подбора (contract quote_fills_for_size). Ошибки: как у price.
    pub fn fillable_sized(&self, side: Side, qty: Decimal) -> Answer<'_, Decimal> {
        self.venue.quote_fills_for_size(&self.pair, side, qty)
    }

    /// Снимок стороны (contract quote_snapshot): только память площадки. Ошибки: как у price; снимка нет.
    pub async fn view(&self, side: Side) -> GatewayResult<View> {
        self.venue.quote_snapshot(&self.pair, side).await.map(View)
    }

    /// Снимок стакана по REST (contract quote_rest). Ошибки: как у площадки.
    pub async fn rest_view(&self, side: Side) -> GatewayResult<View> {
        self.venue.quote_rest(&self.pair, side).await.map(View)
    }

    /// Самый полный стакан, решение 751 (contract quote_deep). Ошибки: как у площадки.
    pub async fn deep_view(&self, side: Side, rows: u32) -> GatewayResult<View> {
        self.venue.quote_deep(&self.pair, side, rows).await.map(View)
    }

    /// Есть ли локальные данные для REST-стакана (contract rest_book_prerequisite). Ошибки: чего нет.
    pub fn rest_ready(&self) -> GatewayResult<()> {
        self.venue.rest_book_prerequisite(&self.pair)
    }

    /// Изломы кривой по маршруту (contract quote_breaks). Ошибки: как у price.
    pub fn breaks_of<'s>(&'s self, side: Side, route: &'s DexRoute, max_qty: Decimal, limit: u32) -> Answer<'s, Vec<Decimal>> {
        self.venue.quote_breaks(&self.pair, side, route, max_qty, limit)
    }

    /// Считается ли котировка из памяти площадки (contract quote_local). Ошибок нет.
    pub fn local_view(&self, side: Side) -> bool {
        self.venue.quote_local(&self.pair, side)
    }

    /// Прямая верха курса (contract rate_bound). Ошибок нет.
    pub fn edge(&self, side: Side) -> RateBound {
        self.venue.rate_bound(&self.pair, side)
    }

    /// Ценовой коридор ордера в валюте пары (contract price_band). Ошибки: как у площадки.
    pub fn band_of(&self) -> Answer<'_, Option<PriceBand>> {
        self.venue.price_band(&self.pair)
    }

    /// Нижняя граница продажи в валюте пары (contract sell_band). Ошибки: как у площадки.
    pub fn floor_of(&self) -> Answer<'_, Option<SellBand>> {
        self.venue.sell_band(&self.pair)
    }

    /// Отпечаток данных котировки (contract signal_epoch). None — площадка его не ведёт. Ошибок нет.
    pub fn epoch(&self) -> Option<String> {
        self.venue.signal_epoch(&self.pair)
    }

    /// Подготовка продажи на время предпроверки (contract warm_presell). Ошибок нет.
    pub fn warm(&self) -> Option<Box<dyn Send + Sync>> {
        self.venue.warm_presell(&self.pair)
    }

    /// Включить запись окна (contract window_tap). Ошибки: как у площадки.
    pub fn tap(&self, sink: TapSink) -> Answer<'_, TapInfo> {
        self.venue.window_tap(&self.pair, sink)
    }

    /// Выключить запись окна (contract window_untap). Ошибки: как у площадки.
    pub fn untap(&self) -> Answer<'_, ()> {
        self.venue.window_untap(&self.pair)
    }
}

/// Котировка продажи после своих продаж других монет, решение 594 (contract quote_after): пары вопросу не нужно. Ошибки: как там.
pub fn price_after(venue: &dyn Venue, q: &Quote, ahead: &[AheadSell]) -> GatewayResult<Quote> {
    venue.quote_after(q, ahead)
}

/// Первая лимитная продажа для проверки правил биржи без запроса (contract local_sell_rules). Принимает: монету с тикером площадки,
/// валюту пары, количество, худшую цену и лучшего покупателя в валюте пары. Ошибок нет.
pub fn local_order(on: Asset, cash: &Cash, qty: Decimal, worst: OwnPx, best_bid: OwnPx) -> LocalSellOrder {
    LocalSellOrder { asset: Pair::new(on, cash.clone()), qty, worst, best_bid }
}

/// Снимок стороны: тот же хэндл площадки. Число расчёта — `price` и `unit`, цена ордера — `own`.
#[derive(Clone)]
pub struct View(QuoteSnapshot);

impl View {
    /// Снимок, собранный не дверью: запись реплея, стенд теста. Ошибок нет.
    pub fn over(snap: QuoteSnapshot) -> View {
        View(snap)
    }

    /// Тот же снимок в обёртке (return_depth_book.rs — после соседей). Ошибок нет.
    pub(super) fn wrap(&self, f: impl FnOnce(QuoteSnapshot) -> QuoteSnapshot) -> View {
        View(f(self.0.clone()))
    }

    /// Котировка на объём по снимку (gateway/frozen.rs quote). Ошибки: как там.
    pub fn price(&self, qty: Decimal) -> Answer<'_, Quote> {
        self.0.quote(qty)
    }

    /// Стакан снимка в валюте сети; None — у снимка стакана нет (DEX). Ошибок нет.
    pub fn unit(&self) -> Option<UnitBook<'_>> {
        self.0.book().map(UnitBook::same)
    }

    /// Стакан снимка в валюте пары; None — у снимка стакана нет (DEX). Ошибок нет.
    pub fn own(&self) -> Option<OwnBook<'_>> {
        self.0.book().map(OwnBook::new)
    }

    /// Прямая верха прибыли стороны DEX (gateway/frozen.rs upper). Отказ: как там.
    pub fn upper<'s>(&'s self, ask: &'s UpperAsk) -> Pin<Box<dyn Future<Output = UpperReply> + Send + 's>> {
        self.0.upper(ask)
    }

    /// Самый полный ли стакан, решение 751. None — обычный. Ошибок нет.
    pub fn asked(&self) -> Option<Asked> {
        self.0.asked()
    }

    /// Когда снят. Ошибок нет.
    pub fn taken_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.0.taken_at()
    }

    /// Что снято — для текста записи. Ошибок нет.
    pub fn describe(&self) -> String {
        self.0.describe()
    }
}

/// Стакан из памяти рынка в валюте пары: ордер, правила пары, показ, время кадра. Принимает: рынок, площадку, её тикер монеты,
/// валюту пары. None — стакана нет. Ошибок нет.
pub fn own_book<'m>(m: &'m MarketState, v: &VenueId, ticker: &str, cash: &Cash) -> Option<OwnBook<'m>> {
    m.book_raw(v, ticker, cash).map(OwnBook::new)
}

/// То же в валюте сети: расчёт. None — стакана нет. Ошибок нет.
pub fn unit_book<'m>(m: &'m MarketState, v: &VenueId, ticker: &str, cash: &Cash) -> Option<UnitBook<'m>> {
    m.book_raw(v, ticker, cash).map(UnitBook::same)
}

/// Лучшая цена стакана в валюте сети. None — нет уровней. Ошибок нет.
pub fn unit_best(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side) -> Option<UnitPx> {
    m.best_raw(v, ticker, cash, side).map(UnitPx::new)
}

/// Цена самого глубокого уровня на объём, в валюте пары: лимит ордера. None — нет стакана или глубины. Ошибок нет.
pub fn own_deepest(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side, qty: Decimal) -> Option<OwnPx> {
    m.deepest_raw(v, ticker, cash, side, qty).map(OwnPx::new)
}

/// То же обеими ценами одного уровня. None — нет стакана или глубины. Ошибок нет.
pub fn px_deepest(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side, qty: Decimal) -> Option<Px> {
    own_deepest(m, v, ticker, cash, side, qty).map(Px::same)
}

/// Лучшая цена стакана в валюте пары. None — нет уровней. Ошибок нет.
pub fn own_best(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side) -> Option<OwnPx> {
    m.best_raw(v, ticker, cash, side).map(OwnPx::new)
}
