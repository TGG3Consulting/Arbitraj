//! Файл: venues/xt/symbols.rs
//! Что делает: правила торговли пар XT.com (шаги и пределы цены и количества, минимум суммы, точности, состояние,
//! торговля через API, ставка тейкера пары) — справочник в памяти с обновлением по запросу. При той же версии
//! справочника (version) XT список не присылает — прежний остаётся, время получения обновляется (решение 131).
//! Кто вызывает: order_rules.rs, trade.rs, pairs.rs, pairs_watch.rs, market.rs, book.rs.
//! От чего зависит: gateway/symbols_quote.rs (решение 542), rest.rs, symbols_parse.rs (разбор), range.rs (пределы и
//! шаг), ctx.rs, order_rules.rs (признак «не примет наш ордер» — решение 254).
//! Настройки: venue.quote_asset, venue.symbols_refresh_s.
//!
//! Официально (https://doc.xt.com/docs/spot/Market/GetSymbolInformation, `_market/2symbol.md`): GET /v4/public/symbol (10/s/ip), параметр
//! version — «when the request version number is consistent with the response content version, the list will not be
//! returned»; перечень состояний пары — publicModule.md «Symbol state»: ONLINE, OFFLINE, DELISTED.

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
pub use super::range::Range;
use super::rest;
use super::symbols_parse::parse_all;

/// Состояния пары из перечня publicModule.md по порядку; код — номер в перечне (ONLINE = 1). Это перечень
/// документации, не настройка.
const STATES: [&str; 3] = ["ONLINE", "OFFLINE", "DELISTED"];
/// Код состояния «пара торгуется» (ONLINE).
pub const STATE_ONLINE: i64 = 1;

/// Код состояния по имени (1-based номер в перечне; неизвестное — −1). Ошибок нет.
pub fn state_code(s: &str) -> i64 {
    STATES
        .iter()
        .position(|x| *x == s)
        .map_or(-1, |i| i as i64 + 1)
}

/// Имя состояния по коду (для журнала). Ошибок нет.
pub fn state_name(code: i64) -> &'static str {
    usize::try_from(code - 1)
        .ok()
        .and_then(|i| STATES.get(i).copied())
        .unwrap_or("неизвестное")
}

/// Правила одной пары.
#[derive(Debug, Clone)]
pub struct SymbolRules {
    /// Символ XT, например cake_usdt (так он приходит в справочнике).
    pub symbol: String,
    /// Тикер ядра (baseCurrency заглавными).
    pub ticker: String,
    pub price: Range,
    pub qty: Range,
    /// QUOTE_QTY.min — минимум суммы price × quantity у LIMIT.
    pub quote_min: Option<Decimal>,
    /// takerFeeRate пары (доля). None — XT не сообщил: котировки нет.
    pub taker_fee: Option<Decimal>,
    /// Код состояния (state_code) и имя как в ответе.
    pub status: i64,
    pub state_text: String,
    pub trading_enabled: bool,
    pub openapi_enabled: bool,
    /// Можно купить / продать через API: tradingEnabled и openapiEnabled.
    pub api_buy: bool,
    pub api_sell: bool,
    /// orderTypes и timeInForces пары; None — поля нет.
    pub order_types: Option<Vec<String>>,
    pub time_in_forces: Option<Vec<String>>,
    /// Решение 392 (t180): ценовой коридор лимитного ордера — фильтр PROTECTION_LIMIT (symbols_parse.rs price_band);
    /// None — фильтра нет или все его поля null.
    pub price_band: Option<crate::gateway::price_band::PriceBandRule>,
}

impl SymbolRules {
    /// Пара торгуется через API в указанную сторону. Ошибок нет.
    pub fn tradable(&self, buy: bool) -> bool {
        self.status == STATE_ONLINE && if buy { self.api_buy } else { self.api_sell }
    }
}

/// Справочник и его версия, когда получен (для срока — Instant, для ядра — время UTC).
#[derive(Default)]
struct State {
    map: Arc<ByPair<SymbolRules>>,
    version: Option<String>,
    loaded: Option<(Instant, DateTime<Utc>)>,
}

/// Справочник пар (ключ — тикер ядра и валюта пары, решение 770). Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Symbols {
    st: Arc<RwLock<State>>,
    skipped: Skipped,
    /// Решения 542, 770: валюты, с которыми справочник загружен и которые нужны ядру (gateway/symbols_quote.rs).
    pub quote: LoadedQuote,
}

/// Пустой список при той же версии, что у прежнего справочника, — «без изменений». Принимает: число пар ответа,
/// версию ответа, прежнюю версию. Ошибок нет.
pub fn unchanged_empty(n: usize, got: &Option<String>, had: &Option<String>) -> bool {
    n == 0 && got.is_some() && got == had
}

impl Symbols {
    /// Загружает пары к основной валюте биржи и к валютам, нужным ядру (решение 770), — с версией прежнего ответа. Возвращает: число пар.
    /// Ошибки: связь, ответ XT, настройки. Неразборчивые пары к другим валютам — в журнал (при изменении списка).
    pub async fn refresh(&self, ctx: &Ctx) -> GatewayResult<usize> {
        let quotes = self.quote.needed(&ctx.quote_asset()?);
        // Решения 542, 770: версия — только к справочнику, в котором есть все эти валюты. Версия у XT — всего ответа, не пар одной
        // валюты: после смены валют с прежней версией XT списка не пришлёт, и остались бы пары прежних.
        let same = self.quote.holds(&quotes);
        let version = self
            .st
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .version
            .clone()
            .filter(|_| same);
        let p = version.map(|v| vec![("version", v)]).unwrap_or_default();
        let data = rest::public_heavy(ctx, "/v4/public/symbol", p).await?;
        let c = ctx.clone();
        let q = quotes.clone();
        let (version, map, skipped) = tokio::task::spawn_blocking(move || parse_all(&data, &q))
            .await
            .map_err(|e| {
                c.tag(GatewayError::new(
                    ErrorCode::Internal,
                    None,
                    format!("разбор /v4/public/symbol прерван: {e}"),
                ))
            })??;
        let (n, fresh) = {
            let mut st = self.st.write().unwrap_or_else(|p| p.into_inner());
            // 06.11.2026 (живой бот, 21:05:55): ответ с той же версией дал «нет пары ONLINE» у всех 282 монет — XT прислал
            // пустой список symbols, а не убрал поле. Документация («the list will not be returned») не говорит, как именно.
            // Пустой список при той же версии, что у прежнего справочника, — «без изменений», как отсутствие поля.
            let map = map.filter(|m| !(same && unchanged_empty(m.len(), &version, &st.version)));
            let fresh = map.is_some();
            match map {
                Some(map) => st.map = Arc::new(map),
                // Список не прислан (или пуст при той же версии): прежний справочник верен. Его ещё не было или в нём нет нужной
                // валюты (решения 542, 770: прежний не годится) — ошибка, метка валют прежняя (rules — «перечитывается»).
                None if st.loaded.is_some() && same => {}
                None => {
                    return Err(super::errors::bad(
                        "справочник пар без списка symbols при первом запросе или после смены venue.quote_asset",
                        "",
                    ));
                }
            }
            st.version = version;
            st.loaded = Some((Instant::now(), Utc::now()));
            (st.map.len(), fresh)
        };
        // Список не прислан — в справочнике прежние валюты, метка прежняя.
        if fresh {
            self.quote.set_all(quotes.into_iter().map(|(_, q)| q).collect());
            if let Some(m) = self.skipped.news(&skipped) {
                let _ = ctx.journal.write(Level::Warn, "venue.symbols", Some(ID), m, None).await;
            }
        }
        Ok(n)
    }

    /// Ставит разобранный справочник (тесты на записанных ответах); карта по одному тикеру — пары к основной валюте. Ошибок нет.
    pub fn load(&self, map: impl Into<ByPair<SymbolRules>>, at: DateTime<Utc>) {
        let mut st = self.st.write().unwrap_or_else(|p| p.into_inner());
        st.map = Arc::new(map.into());
        st.loaded = Some((Instant::now(), at));
    }

    /// Когда справочник последний раз успешно получен. Ошибок нет.
    pub fn loaded_at(&self) -> Option<DateTime<Utc>> {
        self.st
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .loaded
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
        let loaded = self.st.read().unwrap_or_else(|p| p.into_inner()).loaded;
        if foreign || loaded.is_none_or(|(at, _)| at.elapsed() >= max_age) {
            self.refresh(ctx).await?;
        }
        Ok(())
    }

    /// Справочник целиком (указатель, без копии). Ошибок нет.
    fn all(&self) -> Arc<ByPair<SymbolRules>> {
        self.st
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .map
            .clone()
    }

    /// Правила пары: тикер монеты и валюта пары (решение 770). Ошибка BadResponse — такой пары у XT нет.
    /// Решение 542: справочник загружен для другой venue.quote_asset — StaleData «перечитывается», правил нет.
    pub fn rules(&self, ctx: &Ctx, ticker: &str, cash: &Cash) -> GatewayResult<SymbolRules> {
        self.quote.check_pair(&ctx.settings, ID, cash)?;
        self.all().get(ticker, cash).cloned().ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Пары {} нет в справочнике XT", name(ticker, cash)),
            ))
        })
    }

    /// Правила пары к основной валюте по тикеру. Ошибки: как у rules.
    pub fn get(&self, ctx: &Ctx, ticker: &str) -> GatewayResult<SymbolRules> {
        self.rules(ctx, ticker, &Cash::Base)
    }

    /// Ставка тейкера пары (takerFeeRate) — у каждой пары монеты своя (решение 770). None — пары нет или ставки нет. Ошибок нет.
    pub fn taker_fee(&self, on: &Pair) -> Option<Decimal> {
        self.all().get(&on.ticker, on.cash()).and_then(|r| r.taker_fee)
    }

    /// Состояние пары монеты для ядра (MarketEvent::SpotPairs). Принимает: пару, timeInForce из настройки
    /// venue.order_time_in_force (None — не задан) — для признака «XT не примет наш ордер» (решение 254,
    /// order_rules::order_block). None — пары нет. Ошибок нет.
    pub fn state(&self, on: &Pair, tif: Option<&str>) -> Option<SpotPairState> {
        self.all().get(&on.ticker, on.cash()).map(|r| SpotPairState {
            ticker: on.ticker.clone(),
            status: r.status,
            online: r.status == STATE_ONLINE,
            api_buy: r.api_buy,
            api_sell: r.api_sell,
            step_size: r.qty.step().unwrap_or(Decimal::ZERO),
            min_notional: r.quote_min,
            max_notional: None,
            min_qty: r.qty.min,
            max_qty: r.qty.max,
            order_block: super::order_rules::order_block(r, tif),
            // Решение 392 (ревью t180, Б3): коридор ядру НЕ отдаётся — PROTECTION_LIMIT разобран (SymbolRules.price_band
            // — данные), но опорная цена («latest transaction price») ответом ticker/price документацией не
            // подтверждена; до живой записи (docs/TASKS.md) не гадаем, поведение как до решения 392.
            price_band: None,
            cash: on.cash().clone(),
        })
    }

    /// Символ XT пары монеты. None — пары нет. Ошибок нет.
    pub fn symbol_of(&self, on: &Pair) -> Option<String> {
        self.all().get(&on.ticker, on.cash()).map(|r| r.symbol.clone())
    }
}

#[cfg(test)]
mod same_version_tests {
    use super::unchanged_empty;

    #[test]
    fn empty_list_same_version_is_unchanged() {
        let v = Some("123".to_string());
        assert!(unchanged_empty(0, &v, &v));
        assert!(
            !unchanged_empty(0, &Some("124".into()), &v),
            "новая версия и пусто — честно пусто"
        );
        assert!(!unchanged_empty(5, &v, &v));
        assert!(!unchanged_empty(0, &None, &None));
    }
}
