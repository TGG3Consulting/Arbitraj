//! Файл: core/types/px.rs
//! Что делает: решение 770 — цена в валюте пары (OwnPx) и цена в валюте сети D (UnitPx): разные типы, перехода и
//! арифметики между ними нет, перепутать не даёт сборка. OwnPx уходит в ордер, бронь и сверку с правилами пары; UnitPx —
//! в расчёт, лимиты и сравнения. Px — обе цены одного уровня стакана. OwnBook и UnitBook — стакан в той и другой цене:
//! при одной валюте это ссылка на тот же стакан, без копии. Unit — валюта сети D расчёта и курсы бирж к ней.
//! Кто вызывает: trade.rs (TradeRequest.worst_price), core/sell_split.rs (Lot.price), core/costs_types.rs (CashPlan),
//! адаптеры (читают цену ордера); дверь котировок core/ask.rs (пакет П0.2).
//! От чего зависит: market.rs (OrderBook), trade.rs (Side), gateway/frozen.rs (проход по уровням — одна формула),
//! core/cash_unit.rs (курсы).
//! Настройки: нет.
//!
//! Это стык: менять только через запрос на изменение стыка (docs/AGENTS.md).

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_unit::Rates;
use crate::gateway::frozen;

use super::market::{OrderBook, PriceLevel, VenueId};
use super::trade::Side;

/// Цена в валюте пары: ордер, бронь, правила пары. В JSON — число, как у Decimal.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OwnPx(Decimal);

/// Цена в валюте сети D: расчёт, лимиты, сравнения. В JSON — число, как у Decimal.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnitPx(Decimal);

impl OwnPx {
    /// Принимает: цену в валюте пары. Ошибок нет.
    pub(crate) const fn new(v: Decimal) -> OwnPx {
        OwnPx(v)
    }

    /// Только для тестов: папка tests/ — отдельные программы, `new` им не виден. В работе не звать.
    #[doc(hidden)]
    pub const fn for_test(v: Decimal) -> OwnPx {
        OwnPx::new(v)
    }

    /// Число в валюте пары. Ошибок нет.
    pub const fn get(self) -> Decimal {
        self.0
    }
}

impl UnitPx {
    /// Принимает: цену в валюте сети. Ошибок нет.
    pub(crate) const fn new(v: Decimal) -> UnitPx {
        UnitPx(v)
    }

    /// Только для тестов (как OwnPx::for_test).
    #[doc(hidden)]
    pub const fn for_test(v: Decimal) -> UnitPx {
        UnitPx::new(v)
    }

    /// Число в валюте сети. Ошибок нет.
    pub const fn get(self) -> Decimal {
        self.0
    }
}

impl fmt::Display for OwnPx {
    /// Вид — как у Decimal: тексты с ценой не меняются.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for OwnPx {
    /// Вид — как у Decimal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for UnitPx {
    /// Вид — как у Decimal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for UnitPx {
    /// Вид — как у Decimal.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// Обе цены одного уровня: `own` — в ордер, `unit` — в расчёт.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Px {
    pub own: OwnPx,
    pub unit: UnitPx,
}

impl Px {
    /// Валюта пары и есть валюта сети: обе цены — одно число. Ошибок нет.
    pub const fn same(own: OwnPx) -> Px {
        Px { own, unit: UnitPx::new(own.get()) }
    }
}

/// Уровни стороны: покупатель берёт продавцов, продавец — покупателей. Ошибок нет.
fn side_of(book: &OrderBook, side: Side) -> &[PriceLevel] {
    match side {
        Side::Buy => &book.asks,
        Side::Sell => &book.bids,
    }
}

/// Стакан в валюте пары (как его прислала биржа).
#[derive(Debug, Clone, Copy)]
pub struct OwnBook<'a>(&'a OrderBook);

impl<'a> OwnBook<'a> {
    /// Принимает: стакан биржи. Ошибок нет.
    pub fn new(book: &'a OrderBook) -> OwnBook<'a> {
        OwnBook(book)
    }

    /// Сам кадр биржи со своей валютой: для копии и показа. Ошибок нет.
    pub fn raw(self) -> &'a OrderBook {
        self.0
    }

    /// Когда кадр получен. Ошибок нет.
    pub fn at(self) -> DateTime<Utc> {
        self.0.received_at
    }

    /// Уровни стороны от лучшего, цена — в валюте пары: для чистых функций прохода. Ошибок нет.
    pub fn rows(self, side: Side) -> &'a [PriceLevel] {
        side_of(self.0, side)
    }

    /// Уровни стороны от лучшего: (цена, количество). Ошибок нет.
    pub fn levels(self, side: Side) -> impl Iterator<Item = (OwnPx, Decimal)> + 'a {
        side_of(self.0, side).iter().map(|l| (OwnPx::new(l.price), l.qty))
    }

    /// Лучшая цена стороны. None — сторона пуста. Ошибок нет.
    pub fn best(self, side: Side) -> Option<OwnPx> {
        side_of(self.0, side).first().map(|l| OwnPx::new(l.price))
    }

    /// Цена самого глубокого уровня на объём (gateway/frozen.rs deepest). None — глубины нет. Ошибок нет.
    pub fn deepest(self, side: Side, qty: Decimal) -> Option<OwnPx> {
        frozen::deepest(self.0, side, qty).map(OwnPx::new)
    }

    /// Проход по уровням (gateway/frozen.rs walk). Возвращает: (набрано, сумма в валюте пары). Ошибок нет.
    pub fn walk(self, side: Side, qty: Decimal) -> (Decimal, Decimal) {
        frozen::walk(side_of(self.0, side), qty)
    }
}

/// Стакан в валюте сети. Одна валюта — ссылка на тот же стакан; приведённый через K хранит снимок двери (ask.rs View).
#[derive(Debug, Clone, Copy)]
pub struct UnitBook<'a>(&'a OrderBook);

impl<'a> UnitBook<'a> {
    /// Стакан, чьи цены уже в валюте сети: валюта одна или его привела дверь. Ошибок нет.
    pub fn same(book: &'a OrderBook) -> UnitBook<'a> {
        UnitBook(book)
    }

    /// Когда кадр получен. Ошибок нет.
    pub fn at(self) -> DateTime<Utc> {
        self.0.received_at
    }

    /// Уровни стороны от лучшего, цена — в валюте сети: для чистых функций расчёта. Ошибок нет.
    pub fn rows(self, side: Side) -> &'a [PriceLevel] {
        side_of(self.0, side)
    }

    /// Уровни стороны от лучшего: (цена, количество). Ошибок нет.
    pub fn levels(self, side: Side) -> impl Iterator<Item = (UnitPx, Decimal)> + 'a {
        side_of(self.0, side).iter().map(|l| (UnitPx::new(l.price), l.qty))
    }

    /// Лучшая цена стороны. None — сторона пуста. Ошибок нет.
    pub fn best(self, side: Side) -> Option<UnitPx> {
        side_of(self.0, side).first().map(|l| UnitPx::new(l.price))
    }

    /// Цена самого глубокого уровня на объём (gateway/frozen.rs deepest). None — глубины нет. Ошибок нет.
    pub fn deepest(self, side: Side, qty: Decimal) -> Option<UnitPx> {
        frozen::deepest(self.0, side, qty).map(UnitPx::new)
    }

    /// Проход по уровням (gateway/frozen.rs walk). Возвращает: (набрано, сумма в валюте сети). Ошибок нет.
    pub fn walk(self, side: Side, qty: Decimal) -> (Decimal, Decimal) {
        frozen::walk(side_of(self.0, side), qty)
    }
}

/// Основная валюта площадки.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Main {
    pub name: String,
    /// Задан ли площадке список валют: без него K у неё нет.
    pub listed: bool,
}

/// Основные валюты площадок.
pub type Mains = HashMap<VenueId, Main>;

/// Единица расчёта: валюта сети D и курсы бирж к ней (core/cash_unit.rs) — одни на весь расчёт. Собирается вместе с контекстом направления
/// (core/cash_rate.rs unit), у идущей сделки — из её записи.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub rates: Rates,
    /// Основная валюта каждой площадки: подпись Cash::Base тикера не несёт.
    pub base: Arc<Mains>,
}
