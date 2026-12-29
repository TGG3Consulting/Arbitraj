//! Файл: venues/bingx/symbols.rs
//! Что делает: правила торговли пар BingX (шаг цены, шаг количества, минимальная сумма, статус,
//! разрешены ли покупка и продажа через API) — справочник в памяти с обновлением по запросу.
//! Кто вызывает: trade.rs (округление и проверки перед ордером), pairs.rs (состояние пар подписки для ядра),
//! pairs_watch.rs (обновление раз в venue.symbols_refresh_s).
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, num.rs, ctx.rs, symbols_qty.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s (как часто перечитывать правила пар),
//! venue.ignore_deprecated_qty (решение 293: не соблюдать устаревшие minQty / maxQty по паре — symbols_qty.rs).
//!
//! Официальная документация: «Spot trading symbols» GET /openApi/spot/v1/common/symbols
//! https://bingx-api.github.io/docs-v3/#/en/Spot/Market%20Data/Spot%20trading%20symbols
//! status: 0 offline, 1 online, 5 pre-open, 10 accessed, 25 suspended, 29 pre-delisted, 30 delisted (docs-v3;
//! в api-ai-skills/spot-market — только «1 = active, 0 = inactive»). Торгуется только status 1; что значит 10
//! («accessed») — в документации не объяснено, вопрос Тиграну (PR bingx/symbols-filter): ядру уходит код как есть.
//! apiStateBuy / apiStateSell — можно ли купить / продать через API; в живом ответе 2026-10-24 — boolean у всех пар.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Cash, Pair};
use crate::gateway::by_pair::{ByPair, Skipped, name};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::events::SpotPairState;
use crate::gateway::symbols_quote::LoadedQuote;

use super::ctx::{Ctx, ID};
use super::{num, rest};

/// Статус «пара торгуется» — по официальной документации.
pub const STATUS_ONLINE: i64 = 1;

/// Правила одной пары.
#[derive(Debug, Clone)]
pub struct SymbolRules {
    /// Символ BingX, например CAKE-USDT.
    pub symbol: String,
    pub tick_size: Decimal,
    pub step_size: Decimal,
    pub min_notional: Option<Decimal>,
    pub max_notional: Option<Decimal>,
    /// Решение 662: maxMarketNotional «Maximum notional amount allowed for a single market order», в котируемой монете; −1 и 0 —
    /// неизвестно. Читает только market_sell.rs, ядру не отдаётся.
    pub market_max_notional: Option<Decimal>,
    /// minQty / maxQty (решение 66): docs-v3 «Spot trading symbols» — «Deprecated; can be calculated using
    /// minQty=minNotional/price»; api-ai-skills skills/spot-market/api-reference.md — обычные поля «Minimum / Maximum
    /// order quantity». Живой ответ 2026-10-24: CAKE-USDT minQty 2.672 ≠ minNotional / price. Соблюдаются оба предела.
    /// Решение 293: здесь — как ответил BingX; venue.ignore_deprecated_qty = да у пары (монета или площадка) — оба поля
    /// None при чтении (symbols_qty.rs get_for / state_for). Живой ответ 15.11: SHOPINX-USDT minQty 57505 (≈500 USDT).
    pub min_qty: Option<Decimal>,
    pub max_qty: Option<Decimal>,
    /// Статус по документации.
    pub status: i64,
    pub api_buy: bool,
    pub api_sell: bool,
}

impl SymbolRules {
    /// Пара торгуется через API в указанную сторону.
    pub fn tradable(&self, buy: bool) -> bool {
        self.status == STATUS_ONLINE && if buy { self.api_buy } else { self.api_sell }
    }
}

/// Справочник пар (ключ — тикер монеты и валюта пары, решение 770). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Symbols {
    map: Arc<RwLock<ByPair<SymbolRules>>>,
    loaded: Arc<RwLock<Option<Instant>>>,
    skipped: Skipped,
    /// Время успешного получения по часам (для ядра: свежесть справочника, core/pairs_fresh.rs).
    loaded_at: Arc<RwLock<Option<DateTime<Utc>>>>,
    /// Решение 293: хранилище настроек для state_for (ставит symbols_qty::take; None — пределы как ответил BingX).
    pub(super) qty_store: Arc<RwLock<Option<crate::settings::store::Store>>>,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

impl Symbols {
    /// Загружает все пары к основной валюте биржи и к валютам, нужным ядру (решение 770; решение 293: разбор и загрузка — symbols_qty::take;
    /// неверные значения venue.ignore_deprecated_qty — Warn, symbols_qty::warn_bad). Возвращает: число пар.
    /// Неразборчивая пара к другой валюте пропускается с записью в журнал: торговлю в основной она не останавливает.
    /// Ошибки: связь, ответ BingX, настройки.
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        // Настройка до сети: не задана venue.quote_asset — без запроса, как раньше; читается один раз.
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let data = rest::public(ctx, "/openApi/spot/v1/common/symbols", vec![]).await?;
        // Решение 293: разбор и загрузка — symbols_qty.rs (пределы по настройке снимаются при чтении).
        let (n, skipped) = super::symbols_qty::take_quoted(ctx, self, &data, quotes, Utc::now())?;
        if let Some(m) = self.skipped.news(&skipped) {
            ctx.log(crate::storage::journal::Level::Warn, "venue.symbols", m).await;
        }
        super::symbols_qty::warn_bad(ctx).await;
        Ok(n)
    }

    /// Ставит разобранный справочник (parse_list) и время получения at (ядру — SpotPairs.loaded_at). Вызывает
    /// refresh (at — сейчас); тесты — с записанным ответом и его временем. Карта по одному тикеру — пары к основной валюте
    /// (прогон записи, тесты). Ошибок нет.
    pub fn load(&self, map: impl Into<ByPair<SymbolRules>>, at: DateTime<Utc>) {
        *self.map.write().unwrap_or_else(|p| p.into_inner()) = map.into();
        *self.loaded.write().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
        *self.loaded_at.write().unwrap_or_else(|p| p.into_inner()) = Some(at);
    }

    /// Когда справочник последний раз успешно получен. None — ещё не получен. Ошибок нет.
    pub fn loaded_at(&self) -> Option<DateTime<Utc>> {
        *self.loaded_at.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Перечитывает справочник, если он не загружен, старше venue.symbols_refresh_s, загружен для другой
    /// venue.quote_asset (решение 542 — сразу, не по сроку) или без валюты, нужной ядру.
    /// Ошибки: настройки, связь, ответ BingX.
    pub async fn ensure_fresh(&self, ctx: &Ctx) -> GatewayResult<()> {
        if self.quote.stale(&ctx.settings, ID) || !self.in_time(ctx)? {
            self.refresh(ctx).await?;
        }
        Ok(())
    }

    /// То же перед ордером пары: нужна свежесть справочника и валюта этой пары. Нехватка другой валюты ордер не задерживает — её
    /// дочитает подписка (решение 770). Ошибки: как у refresh.
    pub async fn ensure_pair(&self, ctx: &Ctx, cash: &Cash) -> GatewayResult<()> {
        if !self.is_fresh(ctx, cash)? {
            self.refresh(ctx).await?;
        }
        Ok(())
    }

    /// Тот же срок справочника, что перед ордером; справочник другой venue.quote_asset (решение 542) или без валюты пары — не
    /// свежий. Только чтение памяти и настройки.
    pub(super) fn is_fresh(&self, ctx: &Ctx, cash: &Cash) -> GatewayResult<bool> {
        Ok(self.in_time(ctx)? && self.quote.check_pair(&ctx.settings, ID, cash).is_ok())
    }

    /// Справочник загружен и не старше venue.symbols_refresh_s. Ошибки: настройка не задана.
    fn in_time(&self, ctx: &Ctx) -> GatewayResult<bool> {
        let max_age = Duration::from_secs(ctx.int("venue.symbols_refresh_s")?);
        let loaded = *self.loaded.read().unwrap_or_else(|p| p.into_inner());
        Ok(loaded.is_some_and(|at| at.elapsed() < max_age))
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у BingX нет (или справочник не загружен).
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике BingX", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// Состояние пары монеты для ядра (MarketEvent::SpotPairs). None — пары нет в справочнике. Ошибок нет.
    pub fn state(&self, on: &Pair) -> Option<SpotPairState> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(&on.ticker, on.cash()).map(|r| SpotPairState {
            ticker: on.ticker.clone(),
            status: r.status,
            online: r.status == STATUS_ONLINE,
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

    /// Что делает: единица суммы исполнения пары по символу BingX (например USDC-USDT) — tickSize × stepSize
    /// (gateway/pair_amount.rs, docs-v3 «Spot trading symbols»). Принимает: символ. Возвращает: единицу; None — пары
    /// нет в справочнике или шага нет. Ошибок нет; настройки не читает.
    pub fn quote_unit(&self, symbol: &str) -> Option<Decimal> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        let (_, _, r) = map.iter().find(|(_, _, r)| r.symbol == symbol)?;
        crate::gateway::pair_amount::unit(&[r.tick_size], &[r.step_size])
    }

    /// Символ BingX пары монеты (например CAKE-USDT). None — пары нет в справочнике. Ошибок нет.
    pub fn symbol_of(&self, on: &Pair) -> Option<String> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        map.get(&on.ticker, on.cash()).map(|r| r.symbol.clone())
    }

    /// Пары с этим статусом: тикер, валюта, символ — по тикеру (решение 175: статус 29 «pre-delisted» — делистинги, delist.rs).
    /// Ошибок нет.
    pub fn with_status(&self, status: i64) -> Vec<(String, Cash, String)> {
        let map = self.map.read().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<_> = map
            .iter()
            .filter(|(_, _, r)| r.status == status)
            .map(|(t, cash, r)| (t.to_string(), cash.clone(), r.symbol.clone()))
            .collect();
        v.sort_by(|a, b| (&a.0, &a.2).cmp(&(&b.0, &b.2)));
        v
    }
}

/// Разбор ответа «Spot trading symbols» по основной валюте биржи: пары с котируемой монетой quote (ключ — тикер монеты).
/// Ошибка BadResponse — неверный формат, хотя бы у одной пары.
pub fn parse_list(data: &Value, quote: &str) -> GatewayResult<HashMap<String, SymbolRules>> {
    of_quote(data, quote)?.into_iter().map(|(ticker, symbol, s)| Ok((ticker, parse(s, symbol)?))).collect()
}

/// То же по другой валюте (решение 770): пара с неразборчивым полем не роняет справочник, а пропускается. Возвращает: пары и
/// пропущенные — «символ: причина». Ошибка BadResponse — нет массива symbols или символа.
pub fn parse_other(data: &Value, quote: &str) -> GatewayResult<(HashMap<String, SymbolRules>, Vec<String>)> {
    let (mut map, mut skipped) = (HashMap::new(), vec![]);
    for (ticker, symbol, s) in of_quote(data, quote)? {
        match parse(s, symbol.clone()) {
            Ok(r) => {
                map.insert(ticker, r);
            }
            Err(e) => skipped.push(format!("{symbol}: {}", e.message)),
        }
    }
    Ok((map, skipped))
}

/// Строки пар с котируемой монетой quote: тикер монеты, символ, строка. Ошибка BadResponse — нет массива symbols или символа.
fn of_quote<'a>(data: &'a Value, quote: &str) -> GatewayResult<Vec<(String, String, &'a Value)>> {
    let suffix = format!("-{quote}");
    let mut all = vec![];
    for s in num::arr(data, "symbols")? {
        let symbol = num::text(s, "symbol")?;
        if let Some(ticker) = symbol.strip_suffix(&suffix) {
            all.push((ticker.to_string(), symbol.clone(), s));
        }
    }
    Ok(all)
}

/// Разбор одной пары. Ошибка BadResponse — нет обязательных полей.
fn parse(s: &Value, symbol: String) -> GatewayResult<SymbolRules> {
    Ok(SymbolRules {
        symbol,
        tick_size: num::dec(s, "tickSize")?,
        step_size: num::dec(s, "stepSize")?,
        min_notional: num::dec_opt(s, "minNotional")?,
        max_notional: num::dec_opt(s, "maxNotional")?,
        // Неразборчивый рыночный предел — «неизвестен»: справочник пар из-за него не отбрасывается.
        market_max_notional: s
            .get("maxMarketNotional")
            .and_then(num::to_dec)
            .filter(|x| *x > Decimal::ZERO),
        min_qty: num::dec_opt(s, "minQty")?,
        max_qty: num::dec_opt(s, "maxQty")?,
        status: num::int(s, "status")?,
        api_buy: api_flag(s, "apiStateBuy")?,
        api_sell: api_flag(s, "apiStateSell")?,
    })
}

/// Флаг apiStateBuy / apiStateSell — boolean (docs-v3 «Spot trading symbols»; в живом ответе 2026-10-24 — boolean у
/// всех 2293 пар). Нет поля или другой тип — ответ не понят: BadResponse с куском ответа, справочник целиком не
/// обновляется (действует прежний, ядро видит его возраст — core/pairs_fresh.rs). «Нельзя» по догадке не ставится.
/// Принимает: пару из ответа, имя поля. Ошибки: BadResponse.
pub fn api_flag(s: &Value, field: &str) -> GatewayResult<bool> {
    match s.get(field) {
        Some(Value::Bool(b)) => Ok(*b),
        other => {
            let got = other.map_or("нет поля".to_string(), |v| format!("{v}"));
            let sym = s.get("symbol").map_or(String::new(), |v| v.to_string());
            Err(super::errors::bad(
                &format!("common/symbols: {sym}: {field} не boolean ({got})"),
                &s.to_string(),
            ))
        }
    }
}
