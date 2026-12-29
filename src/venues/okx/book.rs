//! Файл: venues/okx/book.rs
//! Что делает: последние стаканы OKX в памяти и котировка на объём по уровням стакана
//! (сколько заплатим или получим за Q монет, с комиссией taker нашего аккаунта).
//! Решение 217: freeze — снимок стакана и плана комиссии (gateway/frozen.rs FrozenBook) для контракта quote_snapshot;
//! живая котировка — тот же снимок на один вызов (одна формула).
//! Кто вызывает: failover.rs (обновляет стакан; решение 429), mod.rs (quote для ядра; book_confirmed), book_print.rs (print).
//! От чего зависит: core/types, fees.rs, ctx.rs.
//! Настройки: venue.quote_asset (монета комиссии продажи); feed.stale_after_ms (по площадке) — если соединение, по которому пришёл стакан, молчит дольше, данные
//! устарели; venue.book_stale_ms [okx] (обязательна — решение 238) — кадр стакана этой пары старше — котировки нет.
//!
//! Свежесть: живость соединения (любой кадр, включая pong на свой «ping») и (решение 238 — обязательно) по venue.book_stale_ms время
//! последнего кадра стакана самой пары. Раньше у OKX вторая проверка была необязательна: books5 — «Snapshot data will be pushed
//! every 100 ms when there are changes», без изменений — только повтор «If there are no updates to the depth for an
//! extended period(Around 60 seconds) … for the channel that always updates snapshot data, OKX will send the latest
//! snapshot», у books — пустое изменение («for the channel that has incremental data, OKX will send a message with
//! 'asks': [], 'bids': []») (https://www.okx.com/docs-v5/en/, «Order book channel»; уточнено 08.11) — тихая пара без
//! изменений иначе считалась бы устаревшей.
//! Решение 213 (по содержимому; решения 202/213 для всех бирж, Тигран 08.11): тихая пара, у которой сторож ядра
//! подтвердил по REST «первые N уровней стакана на бирже совпадают со стаканом в памяти» (book_print.rs, контракт
//! book_confirmed), — свежая до срока подтверждения, даже если кадра нет дольше venue.book_stale_ms. Живость соединения
//! подтверждение не отменяет. Новый стакан (put) или снятие стакана — подтверждения нет (как у KuCoin, BingX).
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
    /// Решение 202 (для всех бирж, 08.11): свежесть соединений и пар для сторожа ядра (gateway/feed_health.rs).
    pub feed: crate::gateway::feed_reg::FeedReg,
    /// Решение 429: страховка — какой источник стакана пары отдан ядру, последний снимок books5 (backup.rs).
    pub backup: super::backup::Backup,
}

/// Сейчас, unix мс.
fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

impl Books {
    /// Сохраняет свежий стакан и связь с его соединением; время кадра пары — сейчас.
    pub fn put(&self, book: OrderBook, alive: Alive) {
        self.put_at(book, alive, now_ms());
    }

    /// Решение 429: то же, что put, но время кадра пары — когда пришёл кадр (снимок books5 из памяти страховки не
    /// становится свежее, чем был). Принимает: стакан, живость соединения, время кадра (unix мс). Ошибок нет.
    pub fn put_at(&self, book: OrderBook, alive: Alive, seen_ms: i64) {
        let mut m = self.map.write().unwrap_or_else(|p| p.into_inner());
        let seen: Alive = Arc::new(AtomicI64::new(seen_ms));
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
    /// котировка. Принимает: пару, n. Возвращает: отпечаток; None — стакана нет. Ошибок нет.
    pub fn print(&self, on: &Pair, n: usize) -> Option<crate::gateway::feed_health::BookPrint> {
        let m = self.map.read().unwrap_or_else(|p| p.into_inner());
        m.get(&on.ticker, on.cash())
            .map(|(b, ..)| crate::gateway::feed_health::BookPrint::top(&b.bids, &b.asks, n))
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

    /// Котировка на объём (снимок на один вызов — та же формула, что у снимка решения 217).
    /// Принимает: окружение, данные комиссии, пару, сторону, количество монет.
    /// Возвращает: Quote (fillable_qty меньше qty, если глубины не хватает). Ошибки: как у freeze.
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

    /// Решение 217: снимок стакана монеты и плана комиссии на этот момент (копия стакана из памяти).
    /// Принимает: то же, что quote, без количества. Возвращает: FrozenBook.
    /// Ошибки: StaleData — стакана нет, соединение молчит дольше feed.stale_after_ms или
    /// кадра пары нет дольше venue.book_stale_ms и нет подтверждения тихой пары (решение 213); NotConfigured — feed.stale_after_ms не задана; комиссия.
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
        let now = now_ms();
        let silent = now - alive.load(Ordering::Relaxed);
        if silent > stale_ms {
            return Err(stale(
                ctx,
                asset,
                &format!("соединение молчит {silent} мс"),
            ));
        }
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
}

/// Решение 217: снимок стакана и плана комиссии (та же формула у стакана потока — freeze — и у снимка REST для
/// ордера — mod.rs quote_rest, решение 238). Принимает: окружение, данные комиссии, пару, сторону, стакан (во
/// владение). Ошибки: комиссия (ставки нет — StaleData), настройка не задана — NotConfigured.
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
        // Комиссия taker аккаунта (не входит в avg_price). Решение 232: «When you buy on the order book, the fee is
        // charged in the crypto you bought»; «When you sell, the fee is charged on the proceeds of the sale» (OKX Help
        // «Trading Fee Rules FAQ», разд. 6); скидки монетой OKB нет («OKB is charged under the same standard fee
        // rules as any other currency»). «Проверить подключение» требует feeType 0 — «fee is charged in the currency you
        // receive from the trade» (account.rs; модель была USDT — расходилась с этим). Покупка — в монете от
        // количества, продажа — в USDT от суммы. Факт — feeCcy ордера (order_state.rs). Живых ордеров OKX 08.11 нет.
        // Котируемая монета — валюта самой пары (решение 770); основная — из venue.quote_asset.
        fee: BookFee::in_received(
            rates.taker,
            side,
            &asset.ticker,
            &ctx.quote_of(asset.cash())?,
        ),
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
        format!("OKX {on}: {why} — котировки нет"),
    ))
}
