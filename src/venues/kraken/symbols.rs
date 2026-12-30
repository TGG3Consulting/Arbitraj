//! Файл: venues/kraken/symbols.rs
//! Что делает: правила торговли спот-пар Kraken (шаг цены и количества, знаки для чек-суммы стакана, минимумы
//! количества и суммы, торгуется ли пара) — справочник в памяти с обновлением по запросу.
//! Кто вызывает: order_rules.rs, pairs.rs, pairs_watch.rs, market.rs, fees.rs.
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), ctx.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s [kraken].
//!
//! Официально — GET /0/public/AssetPairs (OpenAPI https://docs.kraken.com/openapi/spot-rest.yaml); поля — в шапке
//! symbols_parse.rs. Лимит публичных REST в документации не описан — справочник читается только по сроку.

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
pub use super::symbols_parse::{names, parse_list};

/// Статус пары (свои коды для ядра): торгуется (status online).
pub const STATUS_ONLINE: i64 = 1;
/// cancel_only, reduce_only — не торгуется.
pub const STATUS_OFF: i64 = 0;
/// Прочее (post_only, limit_only и новые значения) — не торгуется ботом.
pub const STATUS_OTHER: i64 = 2;

/// Правила одной пары.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolRules {
    /// Имя пары Kraken для REST (ключ AssetPairs, например CAKEUSDT).
    pub symbol: String,
    /// Имя пары для WebSocket (wsname, например CAKE/USDT).
    pub wsname: String,
    pub tick_size: Decimal,
    /// 10^−lot_decimals.
    pub step_size: Decimal,
    /// Знаки количества (lot_decimals) — шаг ордера и формат чек-суммы стакана.
    pub lot_decimals: u32,
    /// Знаки цены (pair_decimals) — формат чек-суммы стакана.
    pub price_decimals: u32,
    /// ordermin — в базовой монете.
    pub min_qty: Option<Decimal>,
    /// costmin — в котируемой монете.
    pub min_cost: Option<Decimal>,
    /// STATUS_ONLINE / STATUS_OFF / STATUS_OTHER.
    pub status: i64,
    /// status как пришёл (для журнала и причины отказа).
    pub state: String,
}

impl SymbolRules {
    /// Пара торгуется через API (в обе стороны одинаково). Ошибок нет.
    pub fn tradable(&self) -> bool {
        self.status == STATUS_ONLINE
    }
}

/// Когда справочник получен: для срока (Instant) и для ядра (время).
type Loaded = Option<(Instant, DateTime<Utc>)>;

/// Справочник пар (ключ — тикер монеты, актив base, и валюта пары, решение 770). Дешёво клонируется; правила — за Arc (без копии справочника).
#[derive(Clone, Default)]
pub struct Symbols {
    map: Arc<RwLock<Arc<ByPair<SymbolRules>>>>,
    loaded: Arc<RwLock<Loaded>>,
    skipped: Skipped,
    /// Решение 770: имя пары → wsname всех пар биржи. Ордер с потерянным ответом сверяется и после того, как его валюта ушла из набора
    /// ядра (resolve.rs).
    names: Arc<RwLock<Arc<HashMap<String, String>>>>,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

impl Symbols {
    /// Загружает все спот-пары к основной валюте биржи и к валютам, нужным ядру (решение 770). Возвращает: число пар.
    /// Ошибки: связь, ответ Kraken, настройки. Пары с неразборчивыми полями — в журнал (при изменении списка).
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let result = rest::public(ctx, "AssetPairs", vec![]).await?;
        let (mut map, mut skipped) = (ByPair::default(), vec![]);
        for (cash, quote) in &quotes {
            let (got, bad) = parse_list(&result, quote)?;
            map.add(cash, got);
            skipped.extend(bad);
        }
        let n = map.len();
        // Имена — всех пар ответа, одной записью со справочником: потерянный ордер ушедшей валюты ищется в любой миг (критик П2.3, М3).
        self.put(map, names(&result), Utc::now());
        self.quote.set_all(quotes.into_iter().map(|(_, q)| q).collect());
        if let Some(m) = self.skipped.news(&skipped) {
            ctx.log(Level::Warn, "venue.symbols", m).await;
        }
        Ok(n)
    }

    /// Ставит разобранный справочник и время получения. Принимает: карту пар; карта по одному тикеру — пары к основной валюте
    /// (прогон записи, тесты). Ошибок нет.
    pub fn load(&self, map: impl Into<ByPair<SymbolRules>>, at: DateTime<Utc>) {
        let map = map.into();
        let names = map.iter().map(|(_, _, r)| (r.symbol.clone(), r.wsname.clone())).collect();
        self.put(map, names, at);
    }

    fn put(&self, map: ByPair<SymbolRules>, names: HashMap<String, String>, at: DateTime<Utc>) {
        *self.names.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(names);
        *self.map.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(map);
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

    /// wsname пары по имени для REST, в какой бы валюте она ни была. None — такой пары у Kraken нет или справочник не загружен. Ошибок нет.
    pub fn wsname(&self, symbol: &str) -> Option<String> {
        self.names.read().unwrap_or_else(|p| p.into_inner()).get(symbol).cloned()
    }

    /// Весь справочник (указатель, без копии). Ошибок нет.
    pub fn all(&self) -> Arc<ByPair<SymbolRules>> {
        self.map.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у Kraken нет.
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        self.all().get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике Kraken (AssetPairs)", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// Имя пары для REST. None — пары нет. Ошибок нет.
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
            min_notional: r.min_cost,
            max_notional: None,
            min_qty: r.min_qty,
            max_qty: None,
            order_block: None,
            price_band: None,
            cash: on.cash().clone(),
        })
    }
}
