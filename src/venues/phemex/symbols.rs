//! Файл: venues/phemex/symbols.rs
//! Что делает: справочник Phemex в памяти — правила спот-пар (шаги цены и количества, пределы количества и суммы,
//! масштабы) и масштабы монет (valueScale: без них не прочитать ни баланс, ни депозит, ни комиссию) с обновлением по
//! запросу.
//! Кто вызывает: order_rules.rs, pairs.rs, pairs_watch.rs, market.rs, account.rs, deposits.rs, transfers.rs,
//! fund_move.rs, user_stream_conn.rs, mod.rs.
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), ctx.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s, venue.pair_status_listed [phemex].
//!
//! Официально — Query product information GET /public/products (https://phemex-docs.github.io/#query-product-information);
//! поля — шапка symbols_parse.rs. Флагов «покупка/продажа через API» у Phemex нет: обе стороны = «пара торгуется».

use std::collections::HashMap;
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
pub use super::symbols_parse::{Parsed, parse_all, parse_products};

/// Статус пары (свои коды для ядра): status равен venue.pair_status_listed — торгуется.
pub const STATUS_LISTED: i64 = 1;
/// status другой — не торгуется ботом.
pub const STATUS_OTHER: i64 = 0;
/// Поля status у пары нет — не торгуется ботом (проверить на живом ответе).
pub const STATUS_NO_FIELD: i64 = 9;

/// Правила одной спот-пары.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolRules {
    /// Символ Phemex, например sCAKEUSDT.
    pub symbol: String,
    /// Базовая и котируемая монеты.
    pub base: String,
    pub quote: String,
    /// Масштаб цены (…Ep), количества (valueScale базовой) и суммы (valueScale котируемой).
    pub price_scale: u32,
    pub base_scale: u32,
    pub quote_scale: u32,
    /// Шаг цены и количества в масштабированных целых (quoteTickSizeEv, baseTickSizeEv).
    pub tick_ep: i64,
    pub step_ev: i64,
    /// Те же шаги настоящими числами.
    pub tick_size: Decimal,
    pub step_size: Decimal,
    /// Пределы суммы (minOrderValueEv, maxOrderValueEv) и количества (maxBaseOrderSizeEv).
    pub min_notional: Option<Decimal>,
    pub max_notional: Option<Decimal>,
    pub max_qty: Option<Decimal>,
    /// sellPriceLowerLimitPct — нижний предел цены продажи, % последней сделки (sell_limit.rs, решение 688).
    pub sell_low_pct: Option<Decimal>,
    /// STATUS_* и значение status как пришло.
    pub status: i64,
    pub status_text: String,
}

impl SymbolRules {
    /// Пара торгуется через API (в обе стороны одинаково). Ошибок нет.
    pub fn tradable(&self) -> bool {
        self.status == STATUS_LISTED
    }
}

/// Когда справочник получен: для срока (Instant) и для ядра (время).
type Loaded = Option<(Instant, DateTime<Utc>)>;

/// Справочник (ключ пар — тикер монеты и валюта пары, решение 770). Дешёво клонируется; данные — за Arc (без копии всего справочника).
#[derive(Clone, Default)]
pub struct Symbols {
    map: Arc<RwLock<Arc<ByPair<SymbolRules>>>>,
    scales: Arc<RwLock<Arc<HashMap<String, u32>>>>,
    loaded: Arc<RwLock<Loaded>>,
    skipped: Skipped,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

impl Symbols {
    /// Загружает пары к основной валюте биржи и к валютам, нужным ядру (решение 770), и масштабы всех монет. Возвращает: число пар.
    /// Ошибки: связь, ответ Phemex, настройки. Пропущенные пары — в журнал (при изменении списка).
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let q = quotes.clone();
        let listed = ctx.text("venue.pair_status_listed")?;
        let data = rest::public(ctx, "/public/products", vec![], true).await?;
        let (map, scales, skipped) = tokio::task::spawn_blocking(move || parse_all(&data, &q, &listed))
            .await
            .map_err(|e| {
                ctx.tag(GatewayError::new(
                    ErrorCode::Internal,
                    None,
                    format!("разбор /public/products прерван: {e}"),
                ))
            })??;
        let n = map.len();
        self.put(map, scales, Utc::now());
        self.quote.set_all(quotes.into_iter().map(|(_, q)| q).collect());
        if let Some(m) = self.skipped.news(&skipped) {
            ctx.log(Level::Warn, "venue.symbols", m).await;
        }
        Ok(n)
    }

    /// Ставит разобранный справочник одной — основной — валюты и время получения (тесты, прогон записи). Ошибок нет.
    pub fn load(&self, p: Parsed, at: DateTime<Utc>) {
        self.put(p.pairs.into(), p.scales, at);
    }

    /// Ставит пары всех валют, масштабы монет и время получения. Ошибок нет.
    pub fn put(&self, pairs: ByPair<SymbolRules>, scales: HashMap<String, u32>, at: DateTime<Utc>) {
        *self.map.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(pairs);
        *self.scales.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(scales);
        *self.loaded.write().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), at));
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

    /// Все пары (указатель, без копии). Ошибок нет.
    pub fn all(&self) -> Arc<ByPair<SymbolRules>> {
        self.map.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Масштабы монет (указатель, без копии). Ошибок нет.
    pub fn scales(&self) -> Arc<HashMap<String, u32>> {
        self.scales
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Масштаб valueScale монеты. Ошибка BadResponse — монеты нет в справочнике (сумму не прочитать).
    pub fn scale(&self, ctx: &Ctx, currency: &str) -> GatewayResult<u32> {
        self.scales().get(currency).copied().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Монеты {currency} нет в справочнике Phemex (valueScale неизвестен)"),
            ))
        })
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у Phemex нет.
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        self.all().get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике Phemex", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// Символ Phemex пары монеты. None — пары нет. Ошибок нет.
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
            min_qty: None,
            max_qty: r.max_qty,
            order_block: None,
            price_band: None,
            cash: on.cash().clone(),
        })
    }
}
