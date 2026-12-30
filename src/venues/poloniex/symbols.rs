//! Файл: venues/poloniex/symbols.rs
//! Что делает: правила торговли пар Poloniex (шаги цены и количества из priceScale / quantityScale, минимумы и максимумы
//! количества и суммы, границы цены, состояние пары) — справочник в памяти с обновлением по запросу.
//! Кто вызывает: order_rules.rs (правила ордера), pairs.rs (состояние пар для ядра), pairs_watch.rs, mod.rs.
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), ctx.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s [poloniex].
//!
//! Официально — Symbol Information GET /markets («30/с» по IP, Spot → API → Rate Limits)
//! https://api-docs.poloniex.com/spot/api/public/reference-data; поля — в шапке symbols_parse.rs. Флагов «покупка/
//! продажа через API» у Poloniex нет — только state: торгуется лишь NORMAL («PAUSE» — пауза, «POST_ONLY» — только
//! ордера LIMIT_MAKER, наш IOC не пройдёт — код 21341).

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
pub use super::symbols_parse::parse_list;

/// Состояние пары (свои коды для ядра): NORMAL — торгуется.
pub const STATUS_NORMAL: i64 = 1;
/// PAUSE — торговля приостановлена.
pub const STATUS_PAUSE: i64 = 2;
/// POST_ONLY — только LIMIT_MAKER (ордер IOC не пройдёт).
pub const STATUS_POST_ONLY: i64 = 3;
/// Значение state вне перечня документации (пара не торгуется ботом).
pub const STATUS_UNKNOWN: i64 = 9;

/// Правила одной пары.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolRules {
    /// Символ Poloniex, например CAKE_USDT.
    pub symbol: String,
    /// Базовая и котируемая монеты (baseCurrencyName, quoteCurrencyName).
    pub base: String,
    pub quote: String,
    /// Шаг цены = 10^−priceScale.
    pub tick_size: Decimal,
    /// Шаг количества = 10^−quantityScale.
    pub step_size: Decimal,
    /// Наименьшее и наибольшее количество (minQuantity, maxQuantity; «0» у максимума — «no check» → None).
    pub min_qty: Option<Decimal>,
    pub max_qty: Option<Decimal>,
    /// Наименьшая и наибольшая сумма в котируемой монете (minAmount, maxAmount; «0» у максимума → None).
    pub min_notional: Option<Decimal>,
    pub max_notional: Option<Decimal>,
    /// Границы цены: покупка не дороже highestBid, продажа не дешевле lowestAsk («market bound»). None — поля нет или
    /// оно не больше нуля (смысл нуля в документации не описан — проверить на живом ответе).
    pub highest_bid: Option<Decimal>,
    pub lowest_ask: Option<Decimal>,
    /// STATUS_*.
    pub status: i64,
}

impl SymbolRules {
    /// Решение 392 (t180): границы highestBid / lowestAsk как правило ценового коридора для ядра (постоянные границы:
    /// покупка не дороже highestBid, продажа не дешевле lowestAsk — «maximum allowed bid price (market bound)» /
    /// «minimum allowed ask price (market bound)», https://api-docs.poloniex.com/spot/api/public/reference-data).
    /// None — обеих границ нет (поля нет или «0»: смысл нуля в документации не описан). Ошибок нет.
    pub fn price_band(&self) -> Option<crate::gateway::price_band::PriceBandRule> {
        let rule = crate::gateway::price_band::PriceBandRule {
            buy_max: self.highest_bid,
            sell_min: self.lowest_ask,
            reference: "постоянные границы справочника пар: highestBid / lowestAsk (GET /markets)"
                .into(),
            ..Default::default()
        };
        (!rule.is_empty()).then_some(rule)
    }

    /// Пара торгуется через API (в обе стороны одинаково — запрета стороны у Poloniex нет). Ошибок нет.
    pub fn tradable(&self) -> bool {
        self.status == STATUS_NORMAL
    }
}

/// Когда справочник получен: для срока (Instant) и для ядра (время).
type Loaded = Option<(Instant, DateTime<Utc>)>;

/// Справочник пар (ключ — тикер монеты и валюта пары, решение 770). Дешёво клонируется; правила — за Arc (без копии всего справочника).
#[derive(Clone, Default)]
pub struct Symbols {
    map: Arc<RwLock<Arc<ByPair<SymbolRules>>>>,
    loaded: Arc<RwLock<Loaded>>,
    skipped: Skipped,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

impl Symbols {
    /// Загружает все пары к основной валюте биржи и к валютам, нужным ядру (решение 770). Возвращает: число пар.
    /// Ошибки: связь, ответ Poloniex, настройки. Пары с неразборчивыми полями — в журнал (при изменении списка).
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let data = rest::public(ctx, "/markets", vec![]).await?;
        let (mut map, mut skipped) = (ByPair::default(), vec![]);
        for (cash, quote) in &quotes {
            let (got, bad) = parse_list(&data, quote)?;
            map.add(cash, got);
            skipped.extend(bad);
        }
        let n = map.len();
        self.load(map, Utc::now());
        self.quote.set_all(quotes.into_iter().map(|(_, q)| q).collect());
        if let Some(m) = self.skipped.news(&skipped) {
            ctx.log(Level::Warn, "venue.symbols", m).await;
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
        if foreign || !self.in_time(ctx)? {
            self.refresh(ctx).await?;
        }
        Ok(())
    }

    /// Тот же срок справочника, что перед ордером; справочник другой venue.quote_asset — не свежий (решение 542).
    /// Только чтение памяти и настройки.
    pub(super) fn is_fresh(&self, ctx: &Ctx, cash: &Cash) -> GatewayResult<bool> {
        Ok(self.in_time(ctx)? && self.quote.check_pair(&ctx.settings, ID, cash).is_ok())
    }

    /// Справочник загружен и не старше venue.symbols_refresh_s. Ошибка NotConfigured — срок не задан.
    fn in_time(&self, ctx: &Ctx) -> GatewayResult<bool> {
        let max_age = Duration::from_secs(ctx.int("venue.symbols_refresh_s")?);
        let loaded = *self.loaded.read().unwrap_or_else(|p| p.into_inner());
        Ok(loaded.is_some_and(|(at, _)| at.elapsed() < max_age))
    }

    /// Весь справочник (указатель, без копии). Ошибок нет.
    fn all(&self) -> Arc<ByPair<SymbolRules>> {
        self.map.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у Poloniex нет.
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        self.all().get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике Poloniex", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// Символ Poloniex пары монеты. None — пары нет. Ошибок нет.
    pub fn symbol_of(&self, on: &Pair) -> Option<String> {
        self.all().get(&on.ticker, on.cash()).map(|r| r.symbol.clone())
    }

    /// Состояние пары монеты для ядра (MarketEvent::SpotPairs). None — пары нет. Ошибок нет.
    pub fn state(&self, on: &Pair) -> Option<SpotPairState> {
        self.all().get(&on.ticker, on.cash()).map(|r| SpotPairState {
            ticker: on.ticker.clone(),
            status: r.status,
            online: r.tradable(),
            api_buy: r.tradable(),
            api_sell: r.tradable(),
            step_size: r.step_size,
            min_notional: r.min_notional,
            max_notional: r.max_notional,
            min_qty: r.min_qty,
            max_qty: r.max_qty,
            order_block: None,
            price_band: r.price_band().map(Box::new),
            cash: on.cash().clone(),
        })
    }
}
