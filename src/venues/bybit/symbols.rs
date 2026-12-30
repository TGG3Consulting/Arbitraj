//! Файл: venues/bybit/symbols.rs
//! Что делает: правила торговли спот-пар Bybit (шаг цены, шаг количества, минимальная сумма, наибольшее количество
//! лимитного ордера, статус) — справочник в памяти с обновлением по запросу.
//! Кто вызывает: order_rules.rs (правила ордера), pairs.rs (состояние пар для ядра), pairs_watch.rs, wallet.rs.
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), ctx.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s.
//!
//! Официальная документация: GET /v5/market/instruments-info?category=spot (публичный)
//! https://bybit-exchange.github.io/docs/v5/market/instrument — поля в шапке symbols_parse.rs. Признака «торгуется
//! через API» у пары в документации нет (есть только отказ 170157 «The trading pair is not available for api trading»):
//! покупка и продажа через API считаются открытыми у пары со статусом Trading; отказ биржи — OrderRejected.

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
pub use super::symbols_parse::{parse_list, parse_other};

/// Код статуса «Trading» для ядра (SpotPairState.status — целое). Коды — порядок перечня status в документации
/// (enum: PreLaunch, PendingOpen, Trading, Delivering, Closed); неизвестный — −1.
pub const STATUS_TRADING: i64 = 3;

/// Строка статуса Bybit → код ядра. Ошибок нет.
pub fn status_code(s: &str) -> i64 {
    match s {
        "PreLaunch" => 1,
        "PendingOpen" => 2,
        "Trading" => STATUS_TRADING,
        "Delivering" => 4,
        "Closed" => 5,
        _ => -1,
    }
}

/// Правила одной пары.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolRules {
    /// Символ Bybit, например CAKEUSDT.
    pub symbol: String,
    pub tick_size: Decimal,
    pub step_size: Decimal,
    /// minOrderAmt — наименьшая сумма ордера в котируемой монете.
    pub min_notional: Option<Decimal>,
    /// maxLimitOrderQty — наибольшее количество лимитного ордера.
    pub max_qty: Option<Decimal>,
    /// Решение 662: maxMarketOrderQty — наибольшее количество рыночного ордера; читает только market_sell.rs, ядру не
    /// отдаётся. None — биржа не сообщила.
    pub market_max_qty: Option<Decimal>,
    /// Код статуса (status_code) и сама строка Bybit.
    pub status: i64,
    pub status_text: String,
}

impl SymbolRules {
    /// Пара торгуется (статус Trading). Ошибок нет.
    pub fn tradable(&self) -> bool {
        self.status == STATUS_TRADING
    }
}

/// Когда справочник получен: момент процесса (для возраста) и время по часам.
type Loaded = (Instant, DateTime<Utc>);

/// Справочник пар (ключ — тикер монеты и валюта пары, решение 770). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Symbols {
    map: Arc<RwLock<ByPair<SymbolRules>>>,
    loaded: Arc<RwLock<Option<Loaded>>>,
    /// Решение 770: пары к другим валютам с неразборчивыми полями, о которых уже сказано в журнале.
    skipped: Skipped,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

impl Symbols {
    /// Загружает все спот-пары к основной валюте биржи и к валютам, нужным ядру (решение 770). Возвращает: число пар.
    /// Ошибки: связь, ответ Bybit, настройки.
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let p = vec![("category", "spot".to_string())];
        let info = rest::public(ctx, "/v5/market/instruments-info", p).await?;
        let (mut map, mut skipped) = (ByPair::default(), vec![]);
        for (cash, quote) in &quotes {
            if cash.is_base() {
                map.add(cash, parse_list(&info, quote)?);
                continue;
            }
            let (got, bad) = parse_other(&info, quote)?;
            map.add(cash, got);
            skipped.extend(bad);
        }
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
        *self.map.write().unwrap_or_else(|p| p.into_inner()) = map.into();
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

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у Bybit нет.
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике спота Bybit", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// Состояние пары монеты для ядра (MarketEvent::SpotPairs). None — пары нет. Ошибок нет.
    pub fn state(&self, on: &Pair) -> Option<SpotPairState> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(&on.ticker, on.cash()).map(|r| SpotPairState {
            ticker: on.ticker.clone(),
            status: r.status,
            online: r.tradable(),
            api_buy: r.tradable(),
            api_sell: r.tradable(),
            step_size: r.step_size,
            min_notional: r.min_notional,
            max_notional: None,
            min_qty: None,
            max_qty: r.max_qty,
            order_block: None,
            // Решение 392 (t180): у спота Bybit границы цены лимитного ордера отдаёт API (price_band.rs).
            price_band: Some(Box::new(super::price_band::rule())),
            cash: on.cash().clone(),
        })
    }

    /// Символ Bybit пары. None — пары нет. Ошибок нет.
    pub fn symbol_of(&self, on: &Pair) -> Option<String> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(&on.ticker, on.cash()).map(|r| r.symbol.clone())
    }
}
