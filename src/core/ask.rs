//! Файл: core/ask.rs
//! Что делает: решение 770 — единственная дверь ядра к площадке с вопросом о цене, глубине и коридоре пары. Дверь держит
//! площадку, пару (монета с тикером площадки + валюта пары) и валюту сети; мимо неё вызов площадки не соберётся: контракт
//! принимает Pair, а создаёт Pair только дверь и подписка (сторож tests/ask_door_guard_770.rs).
//! Имена методов двери свои — ни одно не совпадает с методом площадки: сторож отличает обход по тексту.
//! Отсюда же ядро читает память рынка (own_* — в валюте пары, unit_* — в валюте сети) и снимок стороны (View): что читать —
//! цену ордера или число расчёта, решает тип, а не память.
//! Перевод через K — только здесь: quote_in (котировка), View::within (снимок), unit_best, unit_px, unit_sum. Переведённое помечено валютой сети,
//! сырая цена остаётся рядом (Quote.raw, View::own); второй перевод видит метку и ничего не делает. Курсов нет, а пара не к основной
//! валюте — отказ, а не 1:1, и у самих вопросов тоже: price, price_sized, View::price, View::unit. Кому нужна цена пары (её переведут
//! позже или берут одни объёмы), зовёт price_own*: такие места перечислены в стороже. Валюта одна (unit = None) — ответ площадки как
//! есть, тем же запросом, без копий и умножений: добавлена одна проверка метки.
//! Нет K — код NotConfigured (NO_RATE): сам он не появится, продажа по нему не повторяется, причину видит человек.
//! Кто вызывает: весь расчёт и исполнение ядра (costs_quote.rs, trade_ops.rs, exec_book.rs и другие), report/snap_price.rs.
//! От чего зависит: gateway/contract.rs (Venue), gateway/frozen.rs, core/types (Pair, Cash, Unit, OwnBook, UnitBook), market_read.rs.
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use rust_decimal::Decimal;

use crate::core::types::{
    Asset, Cash, DexRoute, Direction, OrderBook, OwnBook, OwnPx, Pair, Px, Quote, RawQuote, Side, Unit, UnitBook, UnitPx, VenueId,
};
use crate::gateway::contract::{LocalSellOrder, Venue};
use crate::gateway::deep_book::Asked;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::frozen::QuoteSnapshot;
use crate::gateway::price_band::PriceBand;
use crate::gateway::quote_ahead::AheadSell;
use crate::gateway::rate_bound::{RateBound, UpperAsk, UpperReply};
use crate::gateway::sell_band::SellBand;
use crate::gateway::tap::{TapInfo, TapSink};

use super::market_state::MarketState;

/// Код отказа «нет K» и «сумма в чужой валюте». Не StaleData: курсы идущей сделки — снимок её входа, повтор их не добавит.
pub const NO_RATE: ErrorCode = ErrorCode::NotConfigured;

/// Ответ площадки: та же работа, что отдал адаптер; дверь оборачивает её, только если цену надо перевести.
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

    /// Тот же вопрос, ответ — в валюте сети этого расчёта (None — валюта одна). Ошибок нет.
    pub fn within(mut self, unit: Option<&'a Unit>) -> Ask<'a> {
        self.unit = unit;
        self
    }

    /// Перевод ответа площадки; валюта одна — та же работа. Ошибки: как у работы; NO_RATE — нет K; курсов нет, а пара не к основной
    /// валюте: площадку тогда не спрашивают.
    fn given<'s>(&'s self, work: Answer<'s, Quote>) -> Answer<'s, Quote> {
        let Some(unit) = self.unit else {
            return if self.pair.cash().is_base() { work } else { no_rate(foreign(&self.venue.id(), self.pair.cash())) };
        };
        Box::pin(async move {
            let q = work.await?;
            let venue = q.venue.clone();
            quote_in(q, Some(unit)).map_err(|e| GatewayError::new(NO_RATE, Some(venue), e))
        })
    }

    /// Снимок по курсам вопроса. Курсов нет — снимок как есть: число расчёта он тогда отдаст только у пары к основной валюте. Ошибки:
    /// NO_RATE — нет K.
    fn seen(&self, snap: QuoteSnapshot) -> GatewayResult<View> {
        let view = View::over(snap);
        match self.unit {
            None => Ok(view),
            unit => view.within(unit).map_err(|e| GatewayError::new(NO_RATE, None, e)),
        }
    }

    /// Котировка на объём в валюте сети (contract quote). Ошибки: как у площадки; NO_RATE — given.
    pub fn price(&self, side: Side, qty: Decimal) -> Answer<'_, Quote> {
        self.given(self.venue.quote(&self.pair, side, qty))
    }

    /// Котировка точки подбора объёма (contract quote_for_size). Ошибки: как у price.
    pub fn price_sized(&self, side: Side, qty: Decimal) -> Answer<'_, Quote> {
        self.given(self.venue.quote_for_size(&self.pair, side, qty))
    }

    /// Котировка на объём в валюте ПАРЫ: её ещё переведут (quote_in видит метку валюты) или берут одни объёмы. Кому можно — список сторожа
    /// ask_door_guard_770. Ошибки: как у площадки.
    pub fn price_own(&self, side: Side, qty: Decimal) -> Answer<'_, Quote> {
        self.venue.quote(&self.pair, side, qty)
    }

    /// То же для точки подбора объёма. Ошибки: как у площадки.
    pub fn price_own_sized(&self, side: Side, qty: Decimal) -> Answer<'_, Quote> {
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
        self.venue.quote_snapshot(&self.pair, side).await.and_then(|s| self.seen(s))
    }

    /// Снимок стакана по REST (contract quote_rest). Ошибки: как у площадки.
    pub async fn rest_view(&self, side: Side) -> GatewayResult<View> {
        self.venue.quote_rest(&self.pair, side).await.and_then(|s| self.seen(s))
    }

    /// Самый полный стакан, решение 751 (contract quote_deep). Ошибки: как у площадки.
    pub async fn deep_view(&self, side: Side, rows: u32) -> GatewayResult<View> {
        self.venue.quote_deep(&self.pair, side, rows).await.and_then(|s| self.seen(s))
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

/// Отказ: пара не к основной валюте, а курсов у расчёта нет.
fn foreign(venue: &VenueId, cash: &Cash) -> String {
    let cur = match cash {
        Cash::Base => "основная",
        Cash::Named(t) => &**t,
        Cash::Token(x) => &*x.0,
    };
    format!("{}: сумма в чужой валюте ({cur}) — в валюту сети не переведена", venue.0)
}

/// Готовый отказ NO_RATE. Ошибок нет.
fn no_rate<'s>(text: String) -> Answer<'s, Quote> {
    Box::pin(std::future::ready(Err(GatewayError::new(NO_RATE, None, text))))
}

/// Котировка в валюте сети: средняя цена и комиссии в валюте пары — через K этой биржи, сырые — в `raw`. Уже переведённая возвращается как
/// есть. Принимает: котировку, единицу расчёта (None — валюта одна). Ошибки: текст — нет K; курсов нет, а валюта не основная.
pub fn quote_in(mut q: Quote, unit: Option<&Unit>) -> Result<Quote, String> {
    let Some(u) = unit else {
        return if q.cash.is_base() { Ok(q) } else { Err(foreign(&q.venue, &q.cash)) };
    };
    let Some(x) = u.ratio(&q.venue, &q.cash).map_err(|e| e.to_string())? else { return Ok(q) };
    let cur = u.name(&q.venue, &q.cash).map_err(|e| e.to_string())?.to_string();
    let (cash, costs) = (u.label(&q.venue).map_err(|e| e.to_string())?, q.costs.clone());
    for c in q.costs.iter_mut().filter(|c| c.asset == cur) {
        c.amount *= x;
        c.asset = u.d().to_string();
    }
    let raw = RawQuote { cash: std::mem::replace(&mut q.cash, cash), avg_price: q.avg_price, cur, costs };
    q.avg_price *= x;
    q.raw = Some(Box::new(raw));
    Ok(q)
}

/// Сумма валюты пары в валюте сети: правило биржи для проверки в D. Ошибки: как у quote_in.
pub fn unit_sum(sum: Decimal, venue: &VenueId, cash: &Cash, unit: Option<&Unit>) -> Result<Decimal, String> {
    let Some(u) = unit else {
        return if cash.is_base() { Ok(sum) } else { Err(foreign(venue, cash)) };
    };
    Ok(u.ratio(venue, cash).map_err(|e| e.to_string())?.map_or(sum, |x| sum * x))
}

/// Цена того же уровня в валюте сети. Ошибки: как у quote_in.
pub fn unit_px(own: OwnPx, venue: &VenueId, cash: &Cash, unit: Option<&Unit>) -> Result<UnitPx, String> {
    unit_sum(own.get(), venue, cash, unit).map(UnitPx::new)
}

/// Снимок стороны: тот же хэндл площадки. Число расчёта — `price` и `unit`, цена ордера — `own`.
#[derive(Clone)]
pub struct View {
    snap: QuoteSnapshot,
    /// Курсы, уже подошедшие снимку. None — их не давали или пара — к основной валюте, она же валюта сети.
    given: Option<Arc<Given>>,
}

/// Курсы снимка и его стакан в валюте сети.
struct Given {
    unit: Unit,
    /// None — валюта пары и есть валюта сети: стакан снимка и годится, копии нет.
    book: Option<OrderBook>,
}

impl View {
    /// Снимок, собранный не дверью: запись реплея, стенд теста. Ошибок нет.
    pub fn over(snap: QuoteSnapshot) -> View {
        View { snap, given: None }
    }

    /// Тот же снимок в обёртке (return_depth_book.rs — после соседей), по тем же курсам. Ошибки: как у within — сырой снимок вместо
    /// переведённого не отдаётся.
    pub(super) fn wrap(&self, f: impl FnOnce(QuoteSnapshot) -> QuoteSnapshot) -> Result<View, String> {
        let new = View::over(f(self.snap.clone()));
        match &self.given {
            None => Ok(new),
            Some(g) => new.within(Some(&g.unit)),
        }
    }

    /// Валюта пары снимка, если курсов у него нет, а валюта не основная: число расчёта он не отдаёт. Ошибок нет.
    fn alien(&self) -> Option<String> {
        if self.given.is_some() {
            return None;
        }
        self.snap.book().filter(|b| !b.cash.is_base()).map(|b| foreign(&b.venue, &b.cash))
    }

    /// Снимок с ценами в валюте сети: каждый уровень — через K биржи; сырой стакан остаётся в `own`. Переводится всегда сырой, поэтому второй
    /// раз K не войдёт. У DEX стакана нет: его цену переводит quote_in. Ошибки: как у quote_in.
    pub fn within(self, unit: Option<&Unit>) -> Result<View, String> {
        let Some(book) = self.snap.book() else { return Ok(self) };
        let Some(u) = unit else {
            return if book.cash.is_base() { Ok(self.raw()) } else { Err(foreign(&book.venue, &book.cash)) };
        };
        let Some(x) = u.ratio(&book.venue, &book.cash).map_err(|e| e.to_string())? else {
            let given = (!book.cash.is_base()).then(|| Arc::new(Given { unit: u.clone(), book: None }));
            return Ok(View { snap: self.snap, given });
        };
        let cash = u.label(&book.venue).map_err(|e| e.to_string())?;
        let mut book = book.clone();
        for l in book.bids.iter_mut().chain(&mut book.asks) {
            l.price *= x;
        }
        book.cash = cash;
        Ok(View { snap: self.snap, given: Some(Arc::new(Given { unit: u.clone(), book: Some(book) })) })
    }

    /// Тот же снимок без перевода: цены пары. Ошибок нет.
    pub fn raw(&self) -> View {
        View::over(self.snap.clone())
    }

    /// Котировка на объём по снимку в валюте сети (gateway/frozen.rs quote). Ошибки: как там; NO_RATE — нет K; курсов снимку не дали, а
    /// пара не к основной валюте.
    pub fn price(&self, qty: Decimal) -> Answer<'_, Quote> {
        if let Some(why) = self.alien() {
            return no_rate(why);
        }
        let work = self.snap.quote(qty);
        let Some(g) = &self.given else { return work };
        Box::pin(async move { quote_in(work.await?, Some(&g.unit)).map_err(|e| GatewayError::new(NO_RATE, None, e)) })
    }

    /// Котировка на объём по снимку в валюте ПАРЫ — как Ask::price_own. Ошибки: как у gateway/frozen.rs quote.
    pub fn price_own(&self, qty: Decimal) -> Answer<'_, Quote> {
        self.snap.quote(qty)
    }

    /// Стакан снимка в валюте сети; None — у снимка стакана нет (DEX) или он к другой валюте, а курсов нет. Ошибок нет.
    pub fn unit(&self) -> Option<UnitBook<'_>> {
        if self.alien().is_some() {
            return None;
        }
        self.given.as_ref().and_then(|g| g.book.as_ref()).or_else(|| self.snap.book()).map(UnitBook::same)
    }

    /// Стакан снимка в валюте пары; None — у снимка стакана нет (DEX). Ошибок нет.
    pub fn own(&self) -> Option<OwnBook<'_>> {
        self.snap.book().map(OwnBook::new)
    }

    /// Прямая верха прибыли стороны DEX (gateway/frozen.rs upper). Отказ: как там.
    pub fn upper<'s>(&'s self, ask: &'s UpperAsk) -> Pin<Box<dyn Future<Output = UpperReply> + Send + 's>> {
        self.snap.upper(ask)
    }

    /// Самый полный ли стакан, решение 751. None — обычный. Ошибок нет.
    pub fn asked(&self) -> Option<Asked> {
        self.snap.asked()
    }

    /// Когда снят. Ошибок нет.
    pub fn taken_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.snap.taken_at()
    }

    /// Что снято — для текста записи. Ошибок нет.
    pub fn describe(&self) -> String {
        self.snap.describe()
    }
}

/// Стакан из памяти рынка в валюте пары: ордер, правила пары, показ, время кадра. Принимает: рынок, площадку, её тикер монеты,
/// валюту пары. None — стакана нет. Ошибок нет.
pub fn own_book<'m>(m: &'m MarketState, v: &VenueId, ticker: &str, cash: &Cash) -> Option<OwnBook<'m>> {
    m.book_raw(v, ticker, cash).map(OwnBook::new)
}

/// Стакан пары к основной валюте, где она и есть валюта сети. None — стакана нет или пара к другой валюте: её курсов вызывающие ещё не дают
/// (чаевые и цена канала — пакет П4.3, подсказка объёма — П4.4). Ошибок нет.
pub fn unit_book<'m>(m: &'m MarketState, v: &VenueId, ticker: &str, cash: &Cash) -> Option<UnitBook<'m>> {
    m.book_raw(v, ticker, cash).filter(|_| cash.is_base()).map(UnitBook::same)
}

/// Лучшая цена стакана в валюте сети. Принимает ещё единицу расчёта (None — валюта одна). None — нет уровней или K. Ошибок нет.
pub fn unit_best(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side, unit: Option<&Unit>) -> Option<UnitPx> {
    unit_px(own_best(m, v, ticker, cash, side)?, v, cash, unit).ok()
}

/// Цена самого глубокого уровня на объём, в валюте пары: лимит ордера. None — нет стакана или глубины. Ошибок нет.
pub fn own_deepest(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side, qty: Decimal) -> Option<OwnPx> {
    m.deepest_raw(v, ticker, cash, side, qty).map(OwnPx::new)
}

/// То же парой цен для ордера: берут `own`, `unit` без курсов — то же число и смысла у второй валюты не имеет (worst.rs). None — нет стакана или
/// глубины. Ошибок нет.
pub fn px_deepest(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side, qty: Decimal) -> Option<Px> {
    own_deepest(m, v, ticker, cash, side, qty).map(Px::same)
}

/// Лучшая цена стакана в валюте пары. None — нет уровней. Ошибок нет.
pub fn own_best(m: &MarketState, v: &VenueId, ticker: &str, cash: &Cash, side: Side) -> Option<OwnPx> {
    m.best_raw(v, ticker, cash, side).map(OwnPx::new)
}
