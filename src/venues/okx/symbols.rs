//! Файл: venues/okx/symbols.rs
//! Что делает: правила торговли спот-пар OKX (шаг цены и количества, минимум и максимум количества, торгуется ли пара)
//! — справочник в памяти с обновлением по запросу.
//! Кто вызывает: order_rules.rs (правила ордера), pairs.rs (состояние пар для ядра), pairs_watch.rs, fees.rs.
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), ctx.rs.
//! Настройки: venue.quote_asset, venue.symbols_refresh_s [okx].
//!
//! Официально — GET /api/v5/public/instruments?instType=SPOT (20 запросов / 2 с по IP) https://www.okx.com/docs-v5/en/
//! «Public Data → REST API → Get instruments»; поля — в шапке symbols_parse.rs. Отдельного списка «пары, разрешённые
//! ключу» и запрета стороны у OKX в документации нет: покупка и продажа через API = state live.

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
use super::symbols_parse::Listed;
pub use super::symbols_parse::parse_list;

/// Статус пары (свои коды для ядра): торгуется (state live, ruleType normal).
pub const STATUS_ONLINE: i64 = 1;
/// state suspend, test или rebase — не торгуется.
pub const STATUS_OFF: i64 = 0;
/// Прочее (preopen, post_only, пред-рынок) — не торгуется ботом.
pub const STATUS_OTHER: i64 = 2;

/// Правила одной пары.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolRules {
    /// instId OKX, например CAKE-USDT.
    pub symbol: String,
    pub tick_size: Decimal,
    pub step_size: Decimal,
    pub min_qty: Option<Decimal>,
    pub max_qty: Option<Decimal>,
    /// Решение 662: предел суммы рыночного ордера в котируемой монете (symbols_parse.rs market_value); None — неизвестен. Читает
    /// только market_sell.rs, ядру не отдаётся.
    pub market_max_value: Option<Decimal>,
    /// STATUS_ONLINE / STATUS_OFF / STATUS_OTHER.
    pub status: i64,
    /// state/ruleType как пришли (для журнала и причины отказа).
    pub state: String,
}

impl SymbolRules {
    /// Пара торгуется через API (в обе стороны одинаково — запрета стороны у OKX нет). Ошибок нет.
    pub fn tradable(&self) -> bool {
        self.status == STATUS_ONLINE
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
    /// Решение 770: instId → состояние и группа ставок всех спот-пар биржи. Ордер с потерянным ответом ищется и после того, как его
    /// валюта ушла из набора ядра (resolve.rs live).
    listed: Arc<RwLock<Arc<HashMap<String, Listed>>>>,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

impl Symbols {
    /// Загружает все спот-пары к основной валюте биржи и к валютам, нужным ядру (решение 770). Возвращает: число пар.
    /// Ошибки: связь, ответ OKX, настройки. Пары с неразборчивыми полями — в журнал (при изменении списка).
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        let q = vec![("instType", "SPOT".to_string())];
        let data = rest::public(ctx, "/api/v5/public/instruments", q).await?;
        let (mut map, mut skipped) = (ByPair::default(), vec![]);
        for (cash, quote) in &quotes {
            let (got, bad) = parse_list(&data, quote)?;
            map.add(cash, got);
            skipped.extend(bad);
        }
        let n = map.len();
        self.load_answer(map, &data, Utc::now());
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
        let listed = map.iter().map(|(_, _, r)| (r.symbol.clone(), Listed { state: r.state.clone(), group: None })).collect();
        self.put(map, listed, at);
    }

    /// Как load, а состояние и группа ставок — у всех пар ответа instruments, и у тех, чьи правила не разобраны. Ошибок нет.
    pub fn load_answer(&self, map: impl Into<ByPair<SymbolRules>>, data: &serde_json::Value, at: DateTime<Utc>) {
        self.put(map.into(), super::symbols_parse::listed(data), at);
    }

    fn put(&self, map: ByPair<SymbolRules>, listed: HashMap<String, Listed>, at: DateTime<Utc>) {
        *self.listed.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(listed);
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

    /// state/ruleType пары по instId, в какой бы валюте она ни была. None — такой пары у OKX нет или справочник не загружен. Ошибок нет.
    pub fn state_of(&self, inst: &str) -> Option<String> {
        self.listed.read().unwrap_or_else(|p| p.into_inner()).get(inst).map(|x| x.state.clone())
    }

    /// Группа ставок комиссии пары по instId (fees.rs). None — в справочнике её нет или он не загружен. Ошибок нет.
    pub fn fee_group(&self, inst: &str) -> Option<String> {
        self.listed.read().unwrap_or_else(|p| p.into_inner()).get(inst)?.group.clone()
    }

    /// Весь справочник (указатель, без копии). Ошибок нет.
    fn all(&self) -> Arc<ByPair<SymbolRules>> {
        self.map.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у OKX нет.
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        self.all().get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике OKX", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// instId пары монеты. None — пары нет. Ошибок нет.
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
            min_notional: None,
            max_notional: None,
            min_qty: r.min_qty,
            max_qty: r.max_qty,
            order_block: None,
            // Решение 392 (ревью t180, Н5): коридор ядру НЕ отдаётся — price-limit для SPOT подтверждён только ссылкой
            // из «Get instruments»; до живой записи (docs/TASKS.md) не гадаем, поведение как до решения 392.
            price_band: None,
            cash: on.cash().clone(),
        })
    }
}
