//! Файл: venues/binance/symbols.rs
//! Что делает: правила торговли пар Binance (шаг цены и количества, пределы цены, количества и суммы, статус, можно ли
//! торговать через API нашему аккаунту) — справочник в памяти с обновлением по запросу.
//! Кто вызывает: order_rules.rs, trade.rs, pairs.rs, pairs_watch.rs, market.rs, tap.rs.
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), ctx.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s.
//!
//! Официально: GET /api/v3/exchangeInfo (вес 20, rest-api «Exchange information») — status (перечень Symbol status в
//! enums.md: PRE_TRADING, TRADING, POST_TRADING, END_OF_DAY, HALT, AUCTION_MATCH, BREAK), фильтры (filters.md);
//! GET /api/v3/account (вес 20) — permissions аккаунта для permissionSets пары. Шаги у Binance явные (tickSize,
//! stepSize) — толкования precision, как у MEXC, нет. Справочник — тысячи пар: разбор вне рабочих потоков (решение 131).

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use crate::core::types::{Cash, Pair};
use crate::gateway::by_pair::{ByPair, Skipped, name};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::SpotPairState;
use crate::gateway::symbols_quote::LoadedQuote;
use crate::storage::journal::Level;

use super::ctx::{Ctx, ID};
use super::rest;
use super::symbols_parse::{account_permissions, parse_all};

/// Статусы пары из перечня enums.md по порядку; код — номер в перечне (TRADING = 2). Код нужен ядру для показа
/// «пара не торгуется (status N)»; имя — status_name. Это не настройка: это перечень документации.
const STATUSES: [&str; 7] = [
    "PRE_TRADING",
    "TRADING",
    "POST_TRADING",
    "END_OF_DAY",
    "HALT",
    "AUCTION_MATCH",
    "BREAK",
];
/// Код статуса «пара торгуется» (TRADING).
pub const STATUS_TRADING: i64 = 2;

/// Код статуса по имени (1-based номер в перечне; неизвестный — −1). Ошибок нет.
pub fn status_code(s: &str) -> i64 {
    STATUSES
        .iter()
        .position(|x| *x == s)
        .map_or(-1, |i| i as i64 + 1)
}

/// Имя статуса по коду (для журнала). Ошибок нет.
pub fn status_name(code: i64) -> &'static str {
    usize::try_from(code - 1)
        .ok()
        .and_then(|i| STATUSES.get(i).copied())
        .unwrap_or("неизвестный")
}

/// Правила одной пары.
#[derive(Debug, Clone)]
pub struct SymbolRules {
    /// Символ Binance, например CAKEUSDT.
    pub symbol: String,
    /// Шаги (PRICE_FILTER.tickSize, LOT_SIZE.stepSize); 0 — правило выключено.
    pub tick_size: Decimal,
    pub step_size: Decimal,
    pub min_price: Option<Decimal>,
    pub max_price: Option<Decimal>,
    pub min_qty: Option<Decimal>,
    pub max_qty: Option<Decimal>,
    pub min_notional: Option<Decimal>,
    pub max_notional: Option<Decimal>,
    /// Решение 662: MARKET_LOT_SIZE maxQty и stepSize — количество рыночного ордера (None — правило выключено); читает только
    /// market_sell.rs, ядру не отдаётся.
    pub market_max_qty: Option<Decimal>,
    pub market_step: Option<Decimal>,
    /// Решение 662: действуют ли минимум и максимум суммы на MARKET (applyMinToMarket / applyToMarket, applyMaxToMarket);
    /// флага нет — да.
    pub min_to_market: bool,
    pub max_to_market: bool,
    /// Код статуса (status_code) и имя как в ответе.
    pub status: i64,
    pub status_text: String,
    /// Можно купить / продать через API: isSpotTradingAllowed и права аккаунта покрывают permissionSets.
    pub api_buy: bool,
    pub api_sell: bool,
    /// Типы ордера пары (orderTypes); None — поля нет (тогда тип проверяет пробный ордер в проверке без исполнения,
    /// у настоящего ордера — сам ордер; решение 412).
    pub order_types: Option<Vec<String>>,
    /// Решение 392 (t180): ценовые коридоры лимитного ордера — фильтры PERCENT_PRICE_BY_SIDE и PERCENT_PRICE
    /// (symbols_parse.rs price_bands; у каждого свой avgPriceMins). Пусто — фильтров нет.
    pub price_bands: Vec<super::price_band::Filter>,
}

impl SymbolRules {
    /// Пара торгуется через API в указанную сторону. Ошибок нет.
    pub fn tradable(&self, buy: bool) -> bool {
        self.status == STATUS_TRADING && if buy { self.api_buy } else { self.api_sell }
    }

    /// Что делает: решение 662 — количество рыночного ордера под фильтр MARKET_LOT_SIZE: не больше maxQty, вниз до его
    /// stepSize (https://github.com/binance/binance-spot-api-docs/blob/master/filters.md#market_lot_size). Принимает: количество.
    /// Возвращает: то же количество, если фильтра нет или он не нарушен. Ошибок нет.
    pub fn market_qty(&self, qty: Decimal) -> Decimal {
        let max = self.market_max_qty.map_or(qty, |m| m.min(qty));
        crate::venues::market_cap::floor(max, self.market_step.unwrap_or_default())
    }
}

/// Когда справочник получен: для срока (Instant) и для ядра (время UTC).
type Loaded = Option<(Instant, DateTime<Utc>)>;

/// Справочник пар (ключ — тикер монеты и валюта пары, решение 770). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Symbols {
    map: Arc<RwLock<Arc<ByPair<SymbolRules>>>>,
    loaded: Arc<RwLock<Loaded>>,
    /// Решение 770: пары к другим валютам с неразборчивыми полями, о которых уже сказано в журнале.
    skipped: Skipped,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
    /// Решение 662: правила исполнения PRICE_RANGE (exec_rules.rs) — обновляет только фон; refresh и load их не трогают.
    pub exec: super::exec_rules::ExecRules,
}

impl Symbols {
    /// Загружает пары к основной валюте биржи и к валютам, нужным ядру (решение 770), и права аккаунта. Возвращает: число пар.
    /// Ошибки: связь, ответ Binance, настройки, ключи (account — подписанный).
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let account = super::account::info(ctx).await?;
        let perms = account_permissions(&account)?;
        let info = rest::public_heavy(ctx, "/api/v3/exchangeInfo", vec![]).await?;
        let (c, wanted) = (ctx.clone(), quotes.clone());
        let (map, skipped) = tokio::task::spawn_blocking(move || parse_all(&info, &wanted, &perms))
            .await
            .map_err(|e| {
                c.tag(GatewayError::new(
                    ErrorCode::Internal,
                    None,
                    format!("разбор exchangeInfo прерван: {e}"),
                ))
            })??;
        let n = map.len();
        self.load(map, Utc::now());
        self.quote.set_all(quotes.into_iter().map(|(_, q)| q).collect());
        if let Some(m) = self.skipped.news(&skipped) {
            let _ = ctx.journal.write(Level::Warn, "venue.symbols", Some(ID), m, None).await;
        }
        Ok(n)
    }

    /// Ставит разобранный справочник и время получения. Принимает: карту пар; карта по одному тикеру — пары к основной валюте
    /// (прогон записи, тесты). Ошибок нет.
    pub fn load(&self, map: impl Into<ByPair<SymbolRules>>, at: DateTime<Utc>) {
        *self.map.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(map.into());
        *self.loaded.write().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), at));
    }

    /// Когда справочник последний раз успешно получен. Ошибок нет.
    pub fn loaded_at(&self) -> Option<DateTime<Utc>> {
        self.loaded
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .map(|(_, at)| at)
    }

    /// Перечитывает справочник, если он не загружен, старше venue.symbols_refresh_s, загружен для другой
    /// venue.quote_asset (решение 542 — сразу, не по сроку) или без валюты, нужной ядру. Ошибки: как у refresh.
    pub async fn ensure_fresh(&self, ctx: &Ctx) -> GatewayResult<()> {
        self.reread_if(ctx, self.quote.stale(&ctx.settings, ID)).await
    }

    /// То же перед ордером и коридором пары: нужна свежесть справочника и валюта этой пары. Нехватка другой валюты ордер не задерживает —
    /// её дочитает подписка (решение 770). Ошибки: как у refresh.
    pub async fn ensure_pair(&self, ctx: &Ctx, cash: &Cash) -> GatewayResult<()> {
        self.reread_if(ctx, self.quote.check_pair(&ctx.settings, ID, cash).is_err()).await
    }

    /// Перечитывает, если справочник чужой (`foreign`), не загружен или старше срока. Ошибки: как у refresh.
    async fn reread_if(&self, ctx: &Ctx, foreign: bool) -> GatewayResult<()> {
        let max_age = Duration::from_secs(ctx.int("venue.symbols_refresh_s")?);
        let loaded = *self.loaded.read().unwrap_or_else(|p| p.into_inner());
        if foreign || loaded.is_none_or(|(at, _)| at.elapsed() >= max_age) {
            self.refresh(ctx).await?;
        }
        Ok(())
    }

    /// Справочник целиком (указатель, без копии). Ошибок нет.
    fn all(&self) -> Arc<ByPair<SymbolRules>> {
        self.map.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у Binance нет.
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        self.all().get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике Binance", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// Состояние пары монеты для ядра (MarketEvent::SpotPairs), с признаком «Binance не примет наш ордер» (решение 254,
    /// order_rules::order_block). None — пары нет. Ошибок нет.
    pub fn state(&self, on: &Pair) -> Option<SpotPairState> {
        self.all().get(&on.ticker, on.cash()).map(|r| SpotPairState {
            ticker: on.ticker.clone(),
            status: r.status,
            online: r.status == STATUS_TRADING,
            api_buy: r.api_buy,
            api_sell: r.api_sell,
            step_size: r.step_size,
            min_notional: r.min_notional,
            max_notional: r.max_notional,
            min_qty: r.min_qty,
            max_qty: r.max_qty,
            order_block: super::order_rules::order_block(r),
            price_band: super::price_band::summary(&r.price_bands).map(Box::new),
            cash: on.cash().clone(),
        })
    }

    /// Тикер монеты и валюта пары по символу Binance (решение 175: делистинги приходят символами). None — такой пары к валютам,
    /// нужным ядру, в справочнике нет. Ошибок нет.
    pub fn pair_of(&self, symbol: &str) -> Option<(String, Cash)> {
        self.all()
            .iter()
            .find(|(_, _, r)| r.symbol == symbol)
            .map(|(t, cash, _)| (t.to_string(), cash.clone()))
    }

    /// Символ Binance пары. None — пары нет. Ошибок нет.
    pub fn symbol_of(&self, on: &Pair) -> Option<String> {
        self.all().get(&on.ticker, on.cash()).map(|r| r.symbol.clone())
    }
}
