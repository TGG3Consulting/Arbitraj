//! Файл: venues/gate/symbols.rs
//! Что делает: правила торговли пар Gate (шаг цены и количества, минимумы и максимумы количества и суммы, статус,
//! можно ли покупать и продавать через API нашим ключом) — справочник в памяти с обновлением по запросу.
//! Кто вызывает: order_rules.rs (правила ордера), pairs.rs (состояние пар для ядра), pairs_watch.rs, wallet.rs (точность).
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), ctx.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s.
//!
//! Официальная документация: GET /spot/currency_pairs (публичный) и GET /account/detail (подписанный, белый список пар
//! ключа) — https://www.gate.com/docs/developers/apiv4/en/ , поля — в шапке symbols_parse.rs.
//! Коды статуса для ядра (поле status события SpotPairs — «как отдаёт биржа»): у Gate статус — строка trade_status;
//! код — её номер в перечне документации: 1 tradable, 2 buyable, 3 sellable, 4 untradable, −1 — иное или нет поля.

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use reqwest::Method;
use rust_decimal::Decimal;

use crate::core::types::{Cash, Pair};
use crate::gateway::by_pair::{ByPair, Skipped, name};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::SpotPairState;
use crate::gateway::symbols_quote::LoadedQuote;
use crate::storage::journal::Level;

use super::ctx::{Ctx, ID};
use super::errors::Op;
use super::rest;
pub use super::symbols_parse::{parse_list, parse_other, whitelist};

/// «tradable: can be bought and sold».
pub const TRADABLE: i64 = 1;
/// «buyable: can be bought».
pub const BUYABLE: i64 = 2;
/// «sellable: can be sold».
pub const SELLABLE: i64 = 3;
/// «untradable: cannot be traded».
pub const UNTRADABLE: i64 = 4;

/// Код статуса по строке trade_status (см. шапку). Ошибок нет.
pub fn status_code(s: Option<&str>) -> i64 {
    match s {
        Some("tradable") => TRADABLE,
        Some("buyable") => BUYABLE,
        Some("sellable") => SELLABLE,
        Some("untradable") => UNTRADABLE,
        _ => -1,
    }
}

/// Правила одной пары.
#[derive(Debug, Clone)]
pub struct SymbolRules {
    /// Символ Gate, например CAKE_USDT.
    pub symbol: String,
    pub tick_size: Decimal,
    pub step_size: Decimal,
    pub min_qty: Option<Decimal>,
    pub max_qty: Option<Decimal>,
    /// Решение 662: market_order_max_stock — максимум количества рыночного ордера (нет или 0 — предела нет); читает только
    /// market_sell.rs, ядру не отдаётся.
    pub market_max_qty: Option<Decimal>,
    pub min_notional: Option<Decimal>,
    pub max_notional: Option<Decimal>,
    /// Код статуса (см. шапку).
    pub status: i64,
    /// Можно купить / продать через API: trade_status, пара в белом списке ключа (если он задан), buy_start/sell_start.
    pub api_buy: bool,
    pub api_sell: bool,
    /// Знаков после запятой у количества (amount_precision).
    pub base_precision: u32,
    /// Решение 521: down_rate «Maximum Quote Decline Percentage» — только для коридора продажи по нажатию человека
    /// (sell_band.rs); правила ордера и вход его не читают.
    pub down_rate: Option<Decimal>,
}

impl SymbolRules {
    /// Пара торгуется по статусу хотя бы в одну сторону. Ошибок нет.
    pub fn online(&self) -> bool {
        matches!(self.status, TRADABLE | BUYABLE | SELLABLE)
    }

    /// Пара торгуется через API в указанную сторону. Ошибок нет.
    pub fn tradable(&self, buy: bool) -> bool {
        self.online() && if buy { self.api_buy } else { self.api_sell }
    }
}

/// Справочник пар (ключ — тикер монеты и валюта пары, решение 770). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Symbols {
    map: Arc<RwLock<ByPair<SymbolRules>>>,
    loaded: Arc<RwLock<Option<Instant>>>,
    loaded_at: Arc<RwLock<Option<DateTime<Utc>>>>,
    /// Решение 770: пары к другим валютам с неразборчивыми полями, о которых уже сказано в журнале.
    skipped: Skipped,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

impl Symbols {
    /// Загружает все пары к основной валюте биржи и к валютам, нужным ядру (решение 770), и белый список пар ключа.
    /// Возвращает: число пар. Ошибки: связь, ответ Gate, настройки, ключи (/account/detail — подписанный).
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let info = rest::public_heavy(ctx, "/spot/currency_pairs", vec![]).await?;
        let detail =
            rest::signed(ctx, Method::GET, "/account/detail", vec![], None, Op::Other).await?;
        let allowed = whitelist(&detail)?;
        let now = Utc::now().timestamp();
        let (mut map, mut skipped) = (ByPair::default(), vec![]);
        for (cash, quote) in &quotes {
            if cash.is_base() {
                map.add(cash, parse_list(&info, quote, &allowed, now)?);
                continue;
            }
            let (got, bad) = parse_other(&info, quote, &allowed, now)?;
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
        *self.loaded.write().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
        *self.loaded_at.write().unwrap_or_else(|p| p.into_inner()) = Some(at);
    }

    /// Когда справочник последний раз успешно получен. Ошибок нет.
    pub fn loaded_at(&self) -> Option<DateTime<Utc>> {
        *self.loaded_at.read().unwrap_or_else(|p| p.into_inner())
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
        if foreign || loaded.is_none_or(|at| at.elapsed() >= max_age) {
            self.refresh(ctx).await?;
        }
        Ok(())
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибки: BadResponse — такой пары у Gate нет; StaleData — справочник загружен для
    /// другой venue.quote_asset и перечитывается (решение 542).
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(ticker, cash).cloned().ok_or_else(|| {
            let m = format!("Пары {} нет в справочнике Gate", name(ticker, cash));
            ctx.tag(GatewayError::new(ErrorCode::BadResponse, None, m))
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
            online: r.online(),
            api_buy: r.api_buy,
            api_sell: r.api_sell,
            step_size: r.step_size,
            min_notional: r.min_notional,
            max_notional: r.max_notional,
            min_qty: r.min_qty,
            max_qty: r.max_qty,
            order_block: None,
            price_band: None,
            cash: on.cash().clone(),
        })
    }

    /// Знаков после запятой у количества монеты пары (amount_precision) — запасная точность вывода, когда точность
    /// сети (decimal из /wallet/currency_chains) ещё не получена (wallet.rs). None — пары нет. Ошибок нет.
    pub fn precision_of(&self, ticker: &str) -> Option<u32> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        if let Some(r) = map.get(ticker, &Cash::Base) {
            return Some(r.base_precision);
        }
        // Решение 770: монета, у которой есть только пара к другой валюте.
        map.iter().filter(|(t, ..)| *t == ticker).map(|(_, _, r)| r.base_precision).min()
    }

    /// Символ Gate пары. None — пары нет. Ошибок нет.
    pub fn symbol_of(&self, on: &Pair) -> Option<String> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(&on.ticker, on.cash()).map(|r| r.symbol.clone())
    }
}
