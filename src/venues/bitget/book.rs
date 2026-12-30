//! Файл: venues/bitget/book.rs
//! Что делает: последние стаканы Bitget в памяти и котировка на объём по уровням стакана
//! (сколько заплатим или получим за Q монет, с комиссией taker нашего аккаунта).
//! Решение 217: freeze — снимок стакана и плана комиссии (gateway/frozen.rs FrozenBook) для контракта quote_snapshot;
//! живая котировка — тот же снимок на один вызов (одна формула). freeze_decided (quote_snapshot) — тот же стакан, по
//! которому котировали, включая снимок REST котировки исполнения у пары без стакана потока (решение 201) — book_decided.rs.
//! Кто вызывает: market.rs (обновляет стакан), mod.rs (quote для ядра; решение 201 — exec_needs_rest и priced для
//! снимка REST котировки исполнения, rest_book.rs).
//! От чего зависит: core/types, fees.rs, ctx.rs.
//! Настройки: feed.stale_after_ms (по площадке) — если соединение, по которому пришёл стакан, молчит дольше, данные
//! устарели; venue.book_stale_ms [bitget] (обязательна — решение 238) — кадр стакана этой пары старше — котировки нет.
//!
//! Свежесть: живость соединения (любой кадр, включая "pong" на свой "ping") и (решение 238 — обязательно) по venue.book_stale_ms время
//! последнего кадра стакана самой пары (кадр с тем же seq тоже обновляет время — ws_conn.rs, решение 109). Шлёт ли
//! Bitget снимок books5/books15 без изменений рынка, на странице Depth Channel не сказано («Default data push frequency
//! for books, books5, books15 is 200ms») — проверить на живой записи; до того venue.book_stale_ms задавать с запасом.
//! Решение 213 (по содержимому, Тигран 08.11): тихая пара, у которой сторож ядра подтвердил по REST «первые N уровней
//! стакана на бирже совпадают со стаканом в памяти» (book_print.rs, контракт book_confirmed), — свежая до срока
//! подтверждения, даже если кадра нет дольше venue.book_stale_ms. Живость соединения подтверждение не отменяет. Новый
//! стакан (put, put_rest) или снятие стакана — подтверждения нет (как у Gate). Котировка исполнения (решение 201,
//! exec_needs_rest) по-прежнему берёт снимок REST, если кадр пары старше venue.book_stale_ms.
//! Решение 238 (Тигран 09.11: «ни одна биржа не идёт в сделку по устаревшему стакану»): venue.book_stale_ms обязательна,
//! как у MEXC, Binance, Bybit, Gate, XT; тихая пара без изменений свежа только по подтверждению сторожа (решение 213),
//! ордер при устаревшем стакане — снимок REST (core/exec_book.rs, mod.rs quote_rest).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, RwLock};

use chrono::Utc;
use rust_decimal::Decimal;

use crate::core::types::{OrderBook, Pair, Quote, Side};
use crate::gateway::by_pair::ByPair;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::frozen::{BookFee, FrozenBook};

use super::ctx::Ctx;
use super::fees::Fees;

/// Время последнего сообщения соединения (unix мс) — общее для соединения и его стаканов.
pub type Alive = Arc<AtomicI64>;

/// Стакан пары, живость его соединения, время последнего кадра стакана пары и срок подтверждения тихой пары
/// (решение 213; 0 — нет) (unix мс).
type Entry = (OrderBook, Alive, Alive, Alive);

/// Стаканы по паре (монета, валюта — решение 770). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Books {
    map: Arc<RwLock<ByPair<Entry>>>,
    /// Решение 217 (исправление по проверке): снимок REST котировки исполнения пары без стакана потока (решение 201,
    /// put_rest не заменил стакан) и когда получен (unix мс) — для снимка рынка на момент решения (freeze_decided).
    pub(super) rest: Arc<RwLock<ByPair<(OrderBook, i64)>>>,
    /// Решение 202 (для всех бирж, 08.11): свежесть соединений и пар потока для сторожа ядра (gateway/feed_health.rs).
    /// Снимок REST котировки исполнения (put_rest) сюда не попадает — только кадры WebSocket (ws_conn.rs).
    pub feed: crate::gateway::feed_reg::FeedReg,
}

/// Сейчас, unix мс.
pub(super) fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

impl Books {
    /// Сохраняет свежий стакан и связь с его соединением; время кадра пары — сейчас.
    pub fn put(&self, book: OrderBook, alive: Alive) {
        let mut m = self.map.write().unwrap_or_else(|p| p.into_inner());
        let seen: Alive = Arc::new(AtomicI64::new(now_ms()));
        let until: Alive = Arc::new(AtomicI64::new(0));
        let (ticker, cash) = (book.asset.ticker.clone(), book.cash.clone());
        m.insert(&ticker, &cash, (book, alive, seen, until));
    }

    /// Решение 213: сторож ядра подтвердил по REST, что книга пары на бирже совпадает со стаканом в памяти, — стакан
    /// свежий до until_ms (unix мс). Стакана нет — ничего. Ошибок нет.
    pub fn confirm(&self, on: &Pair, until_ms: i64) {
        let m = self.map.read().unwrap_or_else(|p| p.into_inner());
        if let Some((_, _, _, until)) = m.get(&on.ticker, on.cash()) {
            until.fetch_max(until_ms, Ordering::Relaxed);
        }
    }

    /// Решение 367 (повторное ревью t163, Б1): биржа сказала «книга новее последнего кадра» — подтверждение тихой пары
    /// снимается сразу (срок 0): стакан снова свеж только по venue.book_stale_ms от кадра. Стакана нет — ничего.
    /// Ошибок нет.
    pub fn unconfirm(&self, on: &Pair) {
        let m = self.map.read().unwrap_or_else(|p| p.into_inner());
        if let Some((_, _, _, until)) = m.get(&on.ticker, on.cash()) {
            until.store(0, Ordering::Relaxed);
        }
    }

    /// Решение 213 (по содержимому): первые n уровней обеих сторон стакана пары в памяти — того, по которому считается
    /// котировка (стакан потока; после котировки исполнения — снимок REST, put_rest). Принимает: пару, n.
    /// Возвращает: отпечаток; None — стакана нет. Ошибок нет.
    pub fn print(&self, on: &Pair, n: usize) -> Option<crate::gateway::feed_health::BookPrint> {
        let m = self.map.read().unwrap_or_else(|p| p.into_inner());
        m.get(&on.ticker, on.cash())
            .map(|(b, ..)| crate::gateway::feed_health::BookPrint::top(&b.bids, &b.asks, n))
    }

    /// Решение 201: стакан пары из снимка REST (котировка исполнения): заменяет стакан и время кадра пары, живость
    /// соединения — прежняя. Пары в памяти нет (подписки нет) — стакан потока не появляется, снимок запоминается
    /// отдельно для снимка рынка на момент решения (решение 217, freeze_decided). Возвращает: заменён ли стакан
    /// потока. Ошибок нет.
    pub fn put_rest(&self, book: OrderBook) -> bool {
        let mut m = self.map.write().unwrap_or_else(|p| p.into_inner());
        match m
            .get(&book.asset.ticker, &book.cash)
            .map(|(_, alive, ..)| alive.clone())
        {
            Some(alive) => {
                let seen: Alive = Arc::new(AtomicI64::new(now_ms()));
                let until: Alive = Arc::new(AtomicI64::new(0));
                let (ticker, cash) = (book.asset.ticker.clone(), book.cash.clone());
                m.insert(&ticker, &cash, (book, alive, seen, until));
                true
            }
            None => {
                drop(m);
                let mut r = self.rest.write().unwrap_or_else(|p| p.into_inner());
                let (ticker, cash) = (book.asset.ticker.clone(), book.cash.clone());
                r.insert(&ticker, &cash, (book, now_ms()));
                false
            }
        }
    }

    /// Кадр стакана пары пришёл, но снимок тот же (решение 109): только время кадра пары. Ошибок нет.
    pub fn touch(&self, on: &Pair) {
        let m = self.map.read().unwrap_or_else(|p| p.into_inner());
        if let Some((_, _, seen, _)) = m.get(&on.ticker, on.cash()) {
            seen.store(now_ms(), Ordering::Relaxed);
        }
    }

    /// Убирает стакан пары (данные недостоверны — например, оборвалось соединение).
    pub fn drop_pair(&self, on: &Pair) {
        self.map
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&on.ticker, on.cash());
    }

    /// Котировка на объём.
    /// Принимает: окружение, кэш комиссий, символ Bitget пары, пару, сторону, количество монет.
    /// Возвращает: Quote (fillable_qty меньше qty, если глубины не хватает).
    /// Ошибки: StaleData — стакана нет, соединение молчит дольше feed.stale_after_ms или
    /// кадра пары нет дольше venue.book_stale_ms и нет подтверждения тихой пары (решение 213); NotConfigured — feed.stale_after_ms или venue.quote_asset не задана; комиссия.
    pub async fn quote(
        &self,
        ctx: &Ctx,
        fees: &Fees,
        symbol: &str,
        asset: &Pair,
        side: Side,
        qty: Decimal,
    ) -> GatewayResult<Quote> {
        Ok(self.freeze(ctx, fees, symbol, asset, side)?.price(qty))
    }

    /// Решение 217: снимок стакана потока монеты и плана комиссии на этот момент (копия стакана из памяти).
    /// Принимает: то же, что quote, без количества. Возвращает: FrozenBook. Ошибки: как у quote.
    pub fn freeze(
        &self,
        ctx: &Ctx,
        fees: &Fees,
        symbol: &str,
        asset: &Pair,
        side: Side,
    ) -> GatewayResult<FrozenBook> {
        let stale_ms = ctx.int("feed.stale_after_ms")? as i64;
        // Решение 238: обязательна у всех бирж (не задана — котировки нет).
        let pair_ms = ctx.int("venue.book_stale_ms")? as i64;
        let book = self
            .map
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(&asset.ticker, asset.cash())
            .cloned();
        let (book, alive, seen, until) =
            book.ok_or_else(|| stale(ctx, asset, "стакана нет"))?;
        let silent = now_ms() - alive.load(Ordering::Relaxed);
        if silent > stale_ms {
            return Err(stale(
                ctx,
                asset,
                &format!("соединение молчит {silent} мс"),
            ));
        }
        let now = now_ms();
        let age = now - seen.load(Ordering::Relaxed);
        let until = until.load(Ordering::Relaxed);
        if age > pair_ms && now > until {
            let tail = if until > 0 {
                format!(", подтверждение биржи истекло {} мс назад", now - until)
            } else {
                String::new()
            };
            return Err(stale(
                ctx,
                asset,
                &format!("кадра стакана пары нет {age} мс (venue.book_stale_ms = {pair_ms}){tail}"),
            ));
        }
        frozen(ctx, fees, symbol, asset, side, book)
    }

    /// Решение 201: нужен ли котировке ИСПОЛНЕНИЯ свежий снимок REST вместо стакана потока: стакана пары нет (поток ещё
    /// не пришёл, площадка без подписки) или кадр пары старше venue.book_stale_ms (неликвидная пара не получает
    /// кадров без изменений — RWA 06.11: 45–55 с при живом соединении). Принимает: окружение, пару.
    /// Возвращает: да / нет. Ошибок нет.
    pub fn exec_needs_rest(&self, ctx: &Ctx, on: &Pair) -> bool {
        let m = self.map.read().unwrap_or_else(|p| p.into_inner());
        let Some((_, _, seen, _)) = m.get(&on.ticker, on.cash()) else {
            return true;
        };
        let age = now_ms() - seen.load(Ordering::Relaxed);
        ctx.int("venue.book_stale_ms")
            .is_ok_and(|pair_ms| age > pair_ms as i64)
    }
}

/// Котировка на объём по данному стакану (поток или снимок REST): проход по уровням, комиссия taker.
/// Принимает: окружение, кэш комиссий, символ, пару, сторону, количество, стакан (во владение — без копии).
/// Ошибки: комиссия.
pub fn priced(
    ctx: &Ctx,
    fees: &Fees,
    symbol: &str,
    asset: &Pair,
    side: Side,
    qty: Decimal,
    book: OrderBook,
) -> GatewayResult<Quote> {
    Ok(frozen(ctx, fees, symbol, asset, side, book)?.price(qty))
}

/// Решение 217: снимок стакана и плана комиссии (та же формула у живой котировки — priced).
/// Принимает: окружение, кэш комиссий, символ, пару, сторону, стакан (копия). Ошибки: комиссия;
/// NotConfigured — venue.quote_asset не задана.
pub fn frozen(
    ctx: &Ctx,
    fees: &Fees,
    symbol: &str,
    asset: &Pair,
    side: Side,
    book: OrderBook,
) -> GatewayResult<FrozenBook> {
    let rates = fees.get(ctx, symbol)?;
    Ok(FrozenBook {
        venue: ctx.venue(),
        asset: asset.asset().clone(),
        side,
        book,
        // Комиссия taker аккаунта (не входит в avg_price). Решение 219: Bitget берёт комиссию из получаемой монеты
        // (Get Order Info, feeDetail.newFees: t — «total trading fees, unit: currency obtained from the transaction»; факт
        // 08.11: покупка — в монете): покупка — в монете от количества, продажа — в котируемой монете (валюта пары) от суммы. Скидка BGB — часть или
        // вся комиссия в BGB, размер скидки в документации нет (fees.rs): расчёт по обычной ставке в получаемой монете —
        // худший случай для количества монет; не хватит BGB — Bitget сам берёт остаток из получаемой монеты (r).
        fee: BookFee {
            rate: rates.taker,
            per_coin: side == Side::Buy,
            asset: if side == Side::Buy {
                asset.ticker.clone()
            } else {
                // Котируемая монета — валюта самой пары (решение 770); основная — из venue.quote_asset.
                ctx.quote_of(asset.cash())?
            },
            paid_in: None,
        },
        taken_at: chrono::Utc::now(),
    })
}

/// Проход по уровням от лучшего — общий для бирж (gateway/frozen.rs, решение 217).
pub use crate::gateway::frozen::walk;

/// Ошибка «данные устарели».
fn stale(ctx: &Ctx, on: &Pair, why: &str) -> GatewayError {
    ctx.tag(GatewayError::new(
        ErrorCode::StaleData,
        None,
        format!("Bitget {on}: {why} — котировки нет"),
    ))
}
