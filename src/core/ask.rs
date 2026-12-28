//! Файл: core/ask.rs
//! Что делает: решение 770 — единственная дверь ядра к площадке с вопросом о цене, глубине и коридоре пары. Дверь держит
//! площадку, пару (монета с тикером площадки + валюта пары) и валюту сети; мимо неё вызов площадки не соберётся: контракт
//! принимает Pair, а создаёт Pair только дверь и подписка (сторож tests/ask_door_guard_770.rs).
//! Имена методов двери свои — ни одно не совпадает с методом площадки: сторож отличает обход по тексту.
//! Сейчас перевода через K нет (пакет П4.1): дверь отдаёт ответ площадки как есть, тем же запросом, без копий и ожиданий.
//! Кто вызывает: весь расчёт и исполнение ядра (costs_quote.rs, trade_ops.rs, exec_book.rs и другие), report/snap_price.rs.
//! От чего зависит: gateway/contract.rs (Venue), core/types (Pair, Cash, Unit).
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cash, DexRoute, Direction, Pair, Quote, Side, Unit};
use crate::gateway::contract::Venue;
use crate::gateway::errors::GatewayResult;
use crate::gateway::frozen::QuoteSnapshot;
use crate::gateway::price_band::PriceBand;
use crate::gateway::quote_ahead::AheadSell;
use crate::gateway::rate_bound::RateBound;
use crate::gateway::sell_band::SellBand;
use crate::gateway::tap::{TapInfo, TapSink};

/// Ответ площадки: та же работа, что отдал адаптер, — дверь её не оборачивает.
type Answer<'a, T> = Pin<Box<dyn Future<Output = GatewayResult<T>> + Send + 'a>>;

/// Вопрос к площадке об одной паре.
pub struct Ask<'a> {
    venue: &'a dyn Venue,
    pair: Pair,
    unit: Option<&'a Unit>,
}

impl<'a> Ask<'a> {
    /// Сторона направления: валюта пары — из него. Принимает: площадку стороны, монету с её тикером (venue_ticker::on_venue),
    /// направление, продажа ли. Ошибок нет.
    pub fn of(venue: &'a dyn Venue, on: Asset, d: &Direction, sell: bool) -> Ask<'a> {
        Ask::of_coin(venue, on, if sell { &d.sell_cash } else { &d.buy_cash }, None)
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
    pub fn view(&self, side: Side) -> Answer<'_, QuoteSnapshot> {
        self.venue.quote_snapshot(&self.pair, side)
    }

    /// Снимок стакана по REST (contract quote_rest). Ошибки: как у площадки.
    pub fn rest_view(&self, side: Side) -> Answer<'_, QuoteSnapshot> {
        self.venue.quote_rest(&self.pair, side)
    }

    /// Самый полный стакан, решение 751 (contract quote_deep). Ошибки: как у площадки.
    pub fn deep_view(&self, side: Side, rows: u32) -> Answer<'_, QuoteSnapshot> {
        self.venue.quote_deep(&self.pair, side, rows)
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
